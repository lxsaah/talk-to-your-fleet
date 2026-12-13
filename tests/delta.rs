//! The hub mirrors the board's `power` record over AimX/TCP and normalizes it.
//! A host AimDB instance stands in for the STM32 board, so this runs without hardware.

use aimdb_client::AimxConnection;
use aimdb_core::{buffer::BufferCfg, remote::SecurityPolicy, AimDbBuilder};
use aimdb_tcp_connector::TcpServer;
use aimdb_tokio_adapter::{net::TokioNet, TokioAdapter, TokioRecordRegistrarExt};
use fleet_contracts::{PowerReadingV1, POWER_V1 as POWER};
use serde_json::json;
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

#[tokio::test]
async fn hub_mirrors_and_migrates_the_board() {
    timeout(Duration::from_secs(20), async {
        let listener = TokioNet::listen("127.0.0.1:0").await.unwrap();
        let board = listener.local_addr().unwrap();
        let mut builder = AimDbBuilder::new()
            .runtime(Arc::new(TokioAdapter))
            .instance_name("delta")
            .with_connector(TcpServer::new(listener).security_policy(SecurityPolicy::read_only()));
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
            .args(["2", "0", "[0,0,0]", &format!("tcp://{board}")])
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

        // Live updates follow the snapshot.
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
