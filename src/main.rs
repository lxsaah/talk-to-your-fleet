mod fleet;
mod hub;
#[cfg(not(feature = "sim"))]
mod sensor;
mod station;

use aimdb_core::remote::{AimxConfig, SecurityPolicy};
use aimdb_tokio_adapter::net::TokioNet;
use aimdb_uds_connector::UdsServer;
use anyhow::{Context, Result};
use std::io::{self, IsTerminal, Read};

// Each node runs in its own process. Synchronous inbound dispatch stays ordered.
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [flag, name, path, version, generation, address] = args.as_slice() {
        anyhow::ensure!(flag == "--node", "expected --node");
        anyhow::ensure!(
            matches!(std::fs::symlink_metadata(path), Err(e) if e.kind()==std::io::ErrorKind::NotFound),
            "socket already exists"
        );
        let remote = UdsServer::from_config(
            AimxConfig::uds_default()
                .socket_path(path)
                .security_policy(SecurityPolicy::read_only()),
        );
        if name == "hub" {
            watch_supervisor();
            let (ports, delta) = serde_json::from_str(address)?;
            return hub::run(remote, ports, delta).await;
        }
        let port = address.parse::<u16>()?;
        let listener = TokioNet::listen(&format!("127.0.0.1:{port}")).await?;
        // Keep the socket bound while the supervisor starts the hub.
        println!(
            "{}",
            listener.local_addr().context("missing TCP address")?.port()
        );
        std::io::stdin().read_exact(&mut [0])?;
        watch_supervisor();
        return station::run(
            name,
            version.parse()?,
            generation.parse()?,
            listener,
            remote,
        )
        .await;
    }
    // `--delta HOST[:PORT]` (or TYF_DELTA) adds the STM32 board as a fourth station.
    let mut args = args;
    let plain = args.iter().any(|arg| arg == "--plain");
    args.retain(|arg| arg != "--plain");
    let dashboard = !plain
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var("TERM").as_deref() != Ok("dumb");
    let delta = match args.as_slice() {
        [] => std::env::var("TYF_DELTA").ok().filter(|v| !v.is_empty()),
        [flag, host] if flag == "--delta" => Some(host.clone()),
        _ => anyhow::bail!("usage: talk-to-your-fleet [--plain] [--delta HOST[:PORT]]"),
    };
    let delta = delta.map(|d| fleet::delta_endpoint(&d)).transpose()?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = fleet::run(delta, dashboard) => result,
        result = tokio::signal::ctrl_c() => Ok(result?),
        _ = terminate.recv() => Ok(())
    }
}

fn watch_supervisor() {
    // A private stdin pipe closes even if the supervisor dies unexpectedly.
    std::thread::spawn(|| {
        let _ = std::io::stdin().read(&mut [0]);
        std::process::exit(0)
    });
}
