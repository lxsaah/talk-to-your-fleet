use crate::contracts::{POWER, STATIONS};
use aimdb_client::AimxConnection;
use anyhow::{bail, Context, Result};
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
        })
    }
    fn spawn(&mut self, generation: u32, address: &str) -> Result<()> {
        let output = if self.name == "hub" {
            Stdio::piped()
        } else {
            Stdio::null()
        };
        let child = Command::new(std::env::current_exe()?)
            .args(["--node", self.name])
            .arg(&self.path)
            .args([&self.version.to_string(), &generation.to_string(), address])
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

async fn start(
    station: &mut Member,
    hub: &mut Member,
    address: &str,
    generation: &mut u32,
) -> Result<()> {
    // Keep generation + tick within the exact integer range of JSON clients.
    *generation = generation
        .checked_add(1)
        .filter(|n| *n < 1 << 21)
        .context("sample generations exhausted")?;
    station.spawn(*generation, address)?;
    station.ready(Some((POWER, *generation))).await?;
    hub.ready(Some((station.name, *generation))).await
}

pub async fn run() -> Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("tyf-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let mut hub = Member::new(dir.path(), "hub", 2)?;
    hub.spawn(0, "-")?;
    let stdout = hub.child.as_mut().unwrap().stdout.take().unwrap();
    let address = timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || std::io::BufReader::new(stdout).lines().next()),
    )
    .await
    .context("hub TCP timeout")??
    .context("hub failed to bind")??;
    hub.ready(None).await?;
    let mut stations = vec![];
    let mut generation = 0;
    for name in STATIONS {
        let mut station = Member::new(dir.path(), name, if name == "beta" { 2 } else { 1 })?;
        start(&mut station, &mut hub, &address, &mut generation).await?;
        stations.push(station);
    }
    println!("Talk to Your Fleet\n");
    for m in stations.iter().chain([&hub]) {
        println!("{}=unix://{}", m.name, m.link.display())
    }
    println!(
        r#"aimdb instance list
aimdb --connect "$alpha" record list
aimdb --connect "$alpha" record get power
aimdb --connect "$hub" record get alpha
aimdb watch instance "$alpha" "$beta" "$gamma" "$hub" --timeout 60
MCP server: aimdb mcp
Commands: upgrade|downgrade|stop|start <station>, status, quit"#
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
                    println!("Expected alpha, beta or gamma");
                    continue;
                };
                match *action {
                    "stop" => m.stop(),
                    "start" if m.child.is_none() => {
                        start(m, &mut hub, &address, &mut generation).await?
                    }
                    "upgrade" | "downgrade" => {
                        let target = if *action == "upgrade" { 2 } else { 1 };
                        if target == m.version {
                            continue;
                        }
                        m.version = target;
                        if m.child.is_some() {
                            m.stop();
                            println!("{} offline", m.name);
                            sleep(Duration::from_secs(5)).await;
                            start(m, &mut hub, &address, &mut generation).await?;
                        }
                    }
                    _ => (),
                }
            }
            _ => println!("Use upgrade|downgrade|stop|start <station>, status or quit"),
        }
    }
}
