mod contracts;
mod fleet;
mod hub;
mod station;
mod transport;
use aimdb_core::remote::{AimxConfig, SecurityPolicy};
use aimdb_uds_connector::UdsServer;
use anyhow::Result;
use std::io::Read;

// Each node runs in its own process. Synchronous inbound dispatch stays ordered.
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [flag, name, path, version, generation, address] = args.as_slice() {
        anyhow::ensure!(flag == "--node", "expected --node");
        // A private stdin pipe closes even if the supervisor dies unexpectedly.
        std::thread::spawn(|| {
            let _ = std::io::stdin().read(&mut [0]);
            std::process::exit(0)
        });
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
            return hub::run(remote).await;
        }
        return station::run(name, version.parse()?, generation.parse()?, address, remote).await;
    }
    anyhow::ensure!(args.is_empty(), "run without arguments");
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = fleet::run() => result,
        result = tokio::signal::ctrl_c() => Ok(result?),
        _ = terminate.recv() => Ok(())
    }
}
