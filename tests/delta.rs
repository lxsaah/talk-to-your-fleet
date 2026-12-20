//! The hub mirrors the board's `power` record over TCP or serial and normalizes it.
//! A host AimDB instance stands in for the STM32 board, so this runs without hardware.

use aimdb_client::AimxConnection;
use aimdb_core::{buffer::BufferCfg, remote::SecurityPolicy, AimDbBuilder};
use aimdb_serial_connector::SerialServer;
use aimdb_tcp_connector::TcpServer;
use aimdb_tokio_adapter::{
    net::{TokioByteStream, TokioNet},
    TokioAdapter, TokioRecordRegistrarExt,
};
use fleet_contracts::{PowerReadingV1, POWER_V1 as POWER};
use serde_json::json;
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

use tokio_serial::{SerialPort, SerialStream};

fn board() -> AimDbBuilder {
    AimDbBuilder::new()
        .runtime(Arc::new(TokioAdapter))
        .instance_name("delta")
}

#[tokio::test]
async fn mirrors_delta_over_tcp() {
    let listener = TokioNet::listen("127.0.0.1:0").await.unwrap();
    let endpoint = format!("tcp://{}", listener.local_addr().unwrap());
    let server = TcpServer::new(listener).security_policy(SecurityPolicy::read_only());
    check_mirror(board().with_connector(server), endpoint).await;
}

// macOS cannot set a baud rate on a pseudo-terminal (ENOTTY), so the hub
// cannot open the virtual port there. The board test covers real serial.
#[cfg_attr(target_os = "macos", ignore = "macOS ptys reject baud-rate changes")]
#[tokio::test]
async fn mirrors_delta_over_serial() {
    let (port, peer) = SerialStream::pair().unwrap();
    let endpoint = format!("serial://{}", peer.name().unwrap());
    let server =
        SerialServer::new(TokioByteStream(port)).security_policy(SecurityPolicy::read_only());
    check_mirror(board().with_connector(server), endpoint).await;
}

async fn check_mirror(mut builder: AimDbBuilder, endpoint: String) {
    timeout(Duration::from_secs(20), async {
        builder.configure(POWER, |reg| {
            reg.buffer(BufferCfg::SingleLatest).with_remote_access();
        });
        let (db, runner) = builder.build().await.unwrap();
        tokio::spawn(runner.run());
        db.produce(
            POWER,
            PowerReadingV1 {
                sample: 41,
                watts: 350,
            },
        )
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hub");
        let mut hub = Command::new(env!("CARGO_BIN_EXE_talk-to-your-fleet"))
            .args(["--node", "hub"])
            .arg(&socket)
            .args(["2", "0", &json!([[0, 0, 0], endpoint]).to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let read = |sample: u64| {
            let socket = socket.clone();
            async move {
                loop {
                    if let Ok(c) = AimxConnection::connect(socket.to_str().unwrap()).await {
                        if let Ok(v) = c.get_record("delta").await {
                            if v.value["sample"] == sample {
                                return (c, v.value);
                            }
                        }
                    }
                    sleep(Duration::from_millis(25)).await;
                }
            }
        };
        let (conn, first) = read(41).await;
        assert_eq!(first, json!({"sample": 41, "milliwatts": 350_000}));
        let delta = conn
            .list_records()
            .await
            .unwrap()
            .into_iter()
            .find(|r| r.record_key == "delta")
            .unwrap();
        assert_eq!(delta.schema_version, Some(2));
        assert!(conn
            .set_record("delta", json!({"sample": 50, "milliwatts": 1}))
            .await
            .is_err());

        // Model B1 pause across the dashboard's three-second stale threshold.
        // The connection stays open and the hub must retain the exact sample.
        sleep(Duration::from_millis(3200)).await;
        assert_eq!(conn.get_record("delta").await.unwrap().value, first);

        // Resume with the next tick of the same boot.
        db.produce(
            POWER,
            PowerReadingV1 {
                sample: 42,
                watts: 352,
            },
        )
        .unwrap();
        assert_eq!(
            read(42).await.1,
            json!({"sample": 42, "milliwatts": 352_000})
        );

        drop(hub.stdin.take());
        assert!(hub.wait().await.unwrap().success());
    })
    .await
    .unwrap();
}
