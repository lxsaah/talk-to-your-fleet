mod dashboard;
use aimdb_client::AimxConnection;
use anyhow::{bail, Context, Result};
use fleet_contracts::{DELTA_PORT, GENERATION_LIMIT, POWER, STATIONS};
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    io::{BufRead, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};

struct Member {
    name: &'static str,
    version: u32,
    path: PathBuf,
    link: PathBuf,
    child: Option<Child>,
    port: u16,
    generation: u32,
}
impl Member {
    fn new(dir: &std::path::Path, name: &'static str, version: u32) -> Result<Self> {
        let path = dir.join(name);
        let link = dir.with_extension(format!("{}-{}.sock", std::process::id(), name));
        std::os::unix::fs::symlink(&path, &link)?;
        Ok(Self {
            name,
            path,
            link,
            version,
            child: None,
            port: 0,
            generation: 0,
        })
    }
    fn spawn(&mut self, address: &str) -> Result<()> {
        let output = if self.name != "hub" {
            Stdio::piped()
        } else {
            Stdio::null()
        };
        let child = Command::new(std::env::current_exe()?)
            .args(["--node", self.name])
            .arg(&self.path)
            .args([
                &self.version.to_string(),
                &self.generation.to_string(),
                address,
            ])
            .stdin(Stdio::piped())
            .stdout(output)
            .spawn()?;
        self.child = Some(child);
        Ok(())
    }
    fn check(&mut self) -> Result<()> {
        if let Some(child) = &mut self.child {
            if let Some(status) = child.try_wait()? {
                bail!("{} exited unexpectedly: {status}", self.name)
            }
        }
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            for _ in 0..20 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&self.path);
        }
    }
    async fn ready(&mut self, reading: Option<(&str, u32)>) -> Result<()> {
        timeout(Duration::from_secs(10), async {
            loop {
                self.check()?;
                if let Ok(conn) = AimxConnection::connect(self.link.to_str().unwrap()).await {
                    let Some((key, generation)) = reading else {
                        return Ok(());
                    };
                    if let Ok(v) = conn.get_record(key).await {
                        if v.value["sample"].as_u64().map(|n| n >> 32) == Some(generation.into()) {
                            return Ok(());
                        }
                    }
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .with_context(|| format!("{} readiness timeout for {reading:?}", self.name))?
    }
}
impl Drop for Member {
    fn drop(&mut self) {
        self.stop();
        if fs::read_link(&self.link).ok().as_ref() == Some(&self.path) {
            let _ = fs::remove_file(&self.link);
        }
    }
}

// The station binds before reporting the port. No temporary listener or
// check-then-bind race is needed. A restart reuses the same client endpoint.
async fn bind_station(station: &mut Member, generation: &mut u32) -> Result<()> {
    // Keep generation + tick in the exact integer range of JSON clients.
    *generation = generation
        .checked_add(1)
        .filter(|n| *n < GENERATION_LIMIT)
        .context("sample generations exhausted")?;
    station.generation = *generation;
    station.spawn(&station.port.to_string())?;
    let stdout = station
        .child
        .as_mut()
        .and_then(|child| child.stdout.take())
        .context("missing station port pipe")?;
    let port = timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || std::io::BufReader::new(stdout).lines().next()),
    )
    .await
    .with_context(|| format!("{} TCP timeout", station.name))??
    .with_context(|| format!("{} failed to bind TCP port {}", station.name, station.port))??;
    station.port = port.parse()?;
    Ok(())
}

async fn start(station: &mut Member, hub: &mut Member, generation: &mut u32) -> Result<()> {
    if station.child.is_none() {
        bind_station(station, generation).await?;
    }
    // Release the station only once the hub's subscriptions are configured.
    station
        .child
        .as_mut()
        .and_then(|child| child.stdin.as_mut())
        .context("missing station control pipe")?
        .write_all(b"1")?;
    station.ready(Some((POWER, station.generation))).await?;
    hub.ready(Some((station.name, station.generation))).await
}

/// Normalizes the board's endpoint: `HOST[:PORT]` or `tcp://HOST[:PORT]` for
/// Ethernet, `serial:///dev/DEVICE[?baud=N]` for the ST-LINK USB serial port.
pub fn delta_endpoint(value: &str) -> Result<String> {
    let value = value.trim();
    if value.starts_with("serial://") {
        let endpoint = aimdb_client::parse_endpoint(value)?;
        anyhow::ensure!(
            endpoint.target.starts_with('/'),
            "expected serial:///dev/DEVICE"
        );
        return Ok(value.to_owned());
    }
    let target = value.strip_prefix("tcp://").unwrap_or(value);
    anyhow::ensure!(!target.contains("://"), "expected TCP or serial endpoint");
    let (host, port) = aimdb_core::session::split_host_port(target, DELTA_PORT)
        .map_err(|e| anyhow::anyhow!("invalid delta endpoint: {e}"))?;
    if host.contains(':') {
        return Ok(format!("tcp://[{host}]:{port}"));
    }
    Ok(format!("tcp://{host}:{port}"))
}

/// One status line for delta.
///
/// Over TCP the supervisor asks the board for its declared schema. A serial
/// line has one client, the hub, so the line reports what the hub mirrors.
async fn delta_status(endpoint: &str, hub: &Member) -> String {
    let result = timeout(Duration::from_secs(2), async {
        if endpoint.starts_with("serial://") {
            let conn = AimxConnection::connect(hub.link.to_str().unwrap())
                .await
                .ok()?;
            // The mirror holds its last value through an outage: an advancing
            // sample is what shows the board is alive.
            let sample = |v: serde_json::Value| v["sample"].as_u64();
            let before = sample(conn.get_record("delta").await.ok()?.value)?;
            sleep(Duration::from_millis(1_100)).await;
            let after = sample(conn.get_record("delta").await.ok()?.value)?;
            return (after != before)
                .then(|| format!("delta  Online  via hub over serial, sample {after}"));
        }
        let conn = AimxConnection::connect(endpoint).await.ok()?;
        let records = conn.list_records().await.ok()?;
        let power = records.iter().find(|r| r.record_key == POWER)?;
        Some(format!(
            "delta  Online  power_reading@{} (STM32)",
            power.schema_version?
        ))
    })
    .await;
    result
        .ok()
        .flatten()
        .unwrap_or_else(|| format!("delta  Offline or silent (STM32 at {endpoint})"))
}

/// Waits for the hub to mirror a first reading from the board.
async fn delta_ready(hub: &Member) -> bool {
    timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(conn) = AimxConnection::connect(hub.link.to_str().unwrap()).await {
                if conn.get_record("delta").await.is_ok() {
                    return;
                }
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .is_ok()
}

pub async fn run(delta: Option<String>, interactive: bool) -> Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("tyf-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let mut hub = Member::new(dir.path(), "hub", 2)?;
    let mut stations = vec![];
    let mut generation = 0;
    for name in STATIONS {
        let mut station = Member::new(dir.path(), name, if name == "beta" { 2 } else { 1 })?;
        bind_station(&mut station, &mut generation).await?;
        stations.push(station);
    }
    let ports: Vec<_> = stations.iter().map(|s| s.port).collect();
    hub.spawn(&serde_json::to_string(&(ports, &delta))?)?;
    hub.ready(None).await?;
    for station in &mut stations {
        start(station, &mut hub, &mut generation).await?;
    }
    if interactive {
        return dashboard::run(&mut stations, &mut hub, &mut generation, delta.as_deref()).await;
    }
    if let Some(endpoint) = &delta {
        if !delta_ready(&hub).await {
            println!("Delta is not reachable at {endpoint} yet. The hub keeps retrying.");
        }
    }
    println!("Talk to Your Fleet\n");
    for m in stations.iter().chain([&hub]) {
        println!("{}=unix://{}", m.name, m.link.display())
    }
    // Over serial the hub holds the line, so the board has no endpoint to watch.
    let delta_tcp = delta.as_deref().is_some_and(|e| e.starts_with("tcp://"));
    match &delta {
        Some(endpoint) if delta_tcp => println!("delta={endpoint}"),
        Some(endpoint) => {
            println!("# delta: the hub holds {endpoint}; inspect the board over its TCP endpoint")
        }
        None => (),
    }
    println!(
        r#"aimdb instance list
aimdb --connect "$alpha" record list
aimdb --connect "$alpha" record get power
aimdb --connect "$hub" record get alpha
aimdb watch instance "$alpha" "$beta" "$gamma" "$hub"{} --timeout 60
MCP server: aimdb mcp
Commands: upgrade|downgrade|stop|start <station>, status, quit"#,
        if delta_tcp { r#" "$delta""# } else { "" }
    );
    let (tx, mut rx) = mpsc::channel(16);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let mut health = tokio::time::interval(Duration::from_millis(250));
    loop {
        for m in stations.iter().chain([&hub]) {
            println!(
                "{:<6} {:<7} power_reading@{}",
                m.name,
                if m.child.is_some() {
                    "Online"
                } else {
                    "Offline"
                },
                m.version
            );
        }
        if let Some(endpoint) = &delta {
            println!("{}", delta_status(endpoint, &hub).await);
        }
        print!("fleet > ");
        std::io::stdout().flush()?;
        let line = loop {
            tokio::select! {
                line = rx.recv() => break line,
                _ = health.tick() => {
                    hub.check()?;
                    for m in &mut stations { m.check()?; }
                }
            }
        };
        let Some(line) = line else { return Ok(()) };
        let line = line?;
        match line.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["quit"] => return Ok(()),
            ["status"] | [] => continue,
            [action, name] if matches!(*action, "stop" | "start" | "upgrade" | "downgrade") => {
                let Some(m) = stations.iter_mut().find(|m| m.name == *name) else {
                    if *name == "delta" {
                        println!("Delta runs on the board. Reset or reflash it there.");
                        continue;
                    }
                    println!("Expected alpha, beta or gamma");
                    continue;
                };
                operate(m, &mut hub, &mut generation, action, true).await?;
            }
            _ => println!("Use upgrade|downgrade|stop|start <station>, status or quit"),
        }
    }
}

async fn operate(
    m: &mut Member,
    hub: &mut Member,
    generation: &mut u32,
    action: &str,
    plain: bool,
) -> Result<()> {
    match action {
        "stop" => m.stop(),
        "start" if m.child.is_none() => start(m, hub, generation).await?,
        "upgrade" | "downgrade" => {
            let target = if action == "upgrade" { 2 } else { 1 };
            if target == m.version {
                return Ok(());
            }
            m.version = target;
            if m.child.is_some() {
                m.stop();
                if plain {
                    println!("{} offline", m.name);
                }
                sleep(Duration::from_secs(5)).await;
                start(m, hub, generation).await?;
            }
        }
        _ => (),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_accepts_host_shorthand_and_aimx_endpoints() {
        assert_eq!(delta_endpoint("board").unwrap(), "tcp://board:7001");
        for url in [
            "tcp://board:7002",
            "tcp://[::1]:7001",
            "serial:///dev/ttyACM0",
            "serial:///dev/ttyACM0?baud=9600",
        ] {
            assert_eq!(delta_endpoint(url).unwrap(), url);
        }
        for invalid in [
            "",
            "tcp://:80",
            "board:bad",
            "serial://relative",
            "serial:///dev/a?baud=bad",
            "udp://board",
        ] {
            assert!(delta_endpoint(invalid).is_err(), "{invalid}");
        }
    }
}
