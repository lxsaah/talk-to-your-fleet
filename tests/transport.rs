use aimdb_client::AimxConnection;
use serde_json::json;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::{sleep, timeout},
};

#[tokio::test]
async fn station_serves_the_same_read_only_record_over_tcp_and_unix() {
    timeout(Duration::from_secs(10), async {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let socket = dir.path().join("alpha");
        let mut command = Command::new(env!("CARGO_BIN_EXE_talk-to-your-fleet"));
        #[cfg(not(feature = "sim"))]
        {
            std::fs::write(dir.path().join("alpha.watts"), "713\n").unwrap();
            command.env("TYF_SENSOR_DIR", dir.path());
        }
        let mut child = command
            .args(["--node", "alpha"])
            .arg(&socket)
            .args(["1", "1", "0", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let port = output.next_line().await.unwrap().unwrap();
        child.stdin.as_mut().unwrap().write_all(b"1").await.unwrap();
        let tcp = format!("tcp://127.0.0.1:{port}");
        for endpoint in [tcp.as_str(), socket.to_str().unwrap()] {
            let conn = loop {
                if let Ok(c) = AimxConnection::connect(endpoint).await {
                    if let Ok(v) = c.get_record("power").await {
                        assert_eq!(v.value["sample"].as_u64().unwrap() >> 32, 1);
                        assert!(v.value["watts"].is_number());
                        #[cfg(not(feature = "sim"))]
                        assert_eq!(v.value["watts"], 713);
                        assert!(v.value.get("version").is_none());
                        break c;
                    }
                }
                sleep(Duration::from_millis(25)).await;
            };
            assert!(conn
                .set_record("power", json!({"sample":9,"watts":9}))
                .await
                .is_err());
            assert_ne!(conn.get_record("power").await.unwrap().value["sample"], 9);
        }
        #[cfg(not(feature = "sim"))]
        {
            let conn = AimxConnection::connect(&tcp).await.unwrap();
            let input = dir.path().join("alpha.watts");
            std::fs::write(&input, "invalid").unwrap();
            let held = conn.get_record("power").await.unwrap().value;
            sleep(Duration::from_millis(1200)).await;
            assert_eq!(conn.get_record("power").await.unwrap().value, held);
            std::fs::write(input, "807").unwrap();
            loop {
                let fresh = conn.get_record("power").await.unwrap().value;
                if fresh["watts"] == 807 {
                    assert!(fresh["sample"].as_u64() > held["sample"].as_u64());
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
        }
        drop(child.stdin.take());
        assert!(child.wait().await.unwrap().success());
    })
    .await
    .unwrap();
}
