use crate::contracts::*;
use aimdb_core::{
    buffer::BufferCfg,
    remote::{AimxConfig, SecurityPolicy},
    AimDbBuilder,
};
use aimdb_tokio_adapter::{TokioAdapter, TokioRecordRegistrarExt};
use aimdb_uds_connector::UdsServer;
use anyhow::{bail, Result};
use futures_util::StreamExt;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::{mpsc, Semaphore},
    time::{interval, timeout},
};
use tokio_util::codec::{FramedRead, LinesCodec};

pub async fn run(
    name: &str,
    path: &str,
    version: u32,
    generation: u32,
    address: &str,
) -> Result<()> {
    // The UDS connector unlinks existing paths before binding.
    match std::fs::symlink_metadata(path) {
        Ok(_) => bail!("socket path already occupied: {path}"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let remote = AimxConfig::uds_default()
        .socket_path(path)
        .security_policy(SecurityPolicy::read_only());
    let mut builder = AimDbBuilder::new()
        .runtime(Arc::new(TokioAdapter))
        .instance_name(name.to_owned())
        .with_connector(UdsServer::from_config(remote));
    macro_rules! register {
        ($key:expr) => {
            builder.configure($key, |reg| {
                reg.buffer(BufferCfg::SingleLatest).with_remote_access();
            })
        };
    }
    if name == "hub" {
        for key in HUB {
            register!(key);
        }
    } else if version == 1 {
        register!(OLD);
    } else {
        register!(NEW);
    }
    let (db, runner) = builder.build().await?;
    tokio::spawn(runner.run());
    if name == "hub" {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        println!("{}", listener.local_addr()?);
        let (tx, mut rx) = mpsc::channel::<(usize, V2)>(32);
        let mut last = [0; 3];
        let slots = Arc::new(Semaphore::new(12));
        loop {
            tokio::select! {
                conn = listener.accept() => {
                    let (stream, _) = conn?;
                    let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
                    let sender = tx.clone();
                    tokio::spawn(async move {
                        let _slot = slot;
                        receive(stream, sender).await;
                    });
                }
                Some((i, value)) = rx.recv() => {
                    // A single writer fences delayed frames from previous generations.
                    if value.sample > last[i] {
                        db.produce(HUB[i], value)?;
                        last[i] = value.sample;
                    }
                }
            }
        }
    }
    let Some(i) = STATIONS.iter().position(|s| *s == name) else {
        bail!("invalid station")
    };
    let mut socket = None;
    let mut timer = interval(Duration::from_secs(1));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    for tick in 0..=u32::MAX {
        timer.tick().await;
        let v = simulate(i, generation, tick);
        let payload = if version == 1 {
            db.produce(OLD, v)?;
            serde_json::to_value(v)?
        } else {
            let w = V2 {
                sample: v.sample,
                milliwatts: v.watts * 1000,
            };
            db.produce(NEW, w)?;
            serde_json::to_value(w)?
        };
        let mut bytes = serde_json::to_vec(&Frame {
            station: name.into(),
            version,
            payload,
        })?;
        bytes.push(b'\n');
        // Retry at the next tick without stalling the station's local record.
        let send = async {
            if socket.is_none() {
                socket = Some(TcpStream::connect(address).await?)
            }
            socket.as_mut().unwrap().write_all(&bytes).await
        };
        if !matches!(timeout(Duration::from_millis(750), send).await, Ok(Ok(()))) {
            socket = None;
        }
    }
    bail!("sample counter exhausted")
}

async fn receive(stream: TcpStream, sender: mpsc::Sender<(usize, V2)>) {
    let mut lines = FramedRead::new(stream, LinesCodec::new_with_max_length(4096));
    let mut owner = None;
    while let Ok(Some(Ok(line))) = timeout(Duration::from_secs(5), lines.next()).await {
        let Ok(frame) = serde_json::from_str::<Frame>(&line) else {
            continue;
        };
        let Ok((i, value)) = frame.decode() else {
            continue;
        };
        if *owner.get_or_insert(i) != i || sender.send((i, value)).await.is_err() {
            break;
        }
    }
}
