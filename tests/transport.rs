use aimdb_client::AimxConnection;
use serde_json::json;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::Command,
    time::{sleep, timeout},
};

#[tokio::test]
async fn hub_frames_replacement_and_read_only_access() {
    timeout(Duration::from_secs(15), async {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hub");
        let mut child = Command::new(env!("CARGO_BIN_EXE_talk-to-your-fleet"))
            .args(["--node", "hub"])
            .arg(&socket)
            .args(["2", "0", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut address)
            .await
            .unwrap();
        let address = address.trim();
        let mut stream = TcpStream::connect(address).await.unwrap();
        let frame = |sample, watts| {
            format!(
                "{}\n",
                json!({"station":"alpha","version":1,"payload":{"sample":sample,"watts":watts}})
            )
        };
        let first = frame(1, 420);
        stream.write_all(&first.as_bytes()[..10]).await.unwrap();
        stream.write_all(&first.as_bytes()[10..]).await.unwrap();
        let conn = loop {
            if let Ok(c) = AimxConnection::connect(socket.to_str().unwrap()).await {
                if let Ok(v) = c.get_record("alpha").await {
                    assert_eq!(v.value, json!({"sample":1,"milliwatts":420000}));
                    break c;
                }
            }
            sleep(Duration::from_millis(25)).await;
        };
        assert!(conn
            .set_record("alpha", json!({"sample":5,"milliwatts":1}))
            .await
            .is_err());
        stream.write_all(&vec![b'x'; 5000]).await.unwrap();
        drop(stream);
        let mut next = TcpStream::connect(address).await.unwrap();
        let input = format!(
            "invalid\n{}{}{}{}",
            frame(3, 422),
            frame(2, 421),
            frame(4, u32::MAX),
            frame(3, 111)
        );
        next.write_all(input.as_bytes()).await.unwrap();
        next.shutdown().await.unwrap();
        let mut end = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut next, &mut end)
            .await
            .unwrap();
        loop {
            let v = conn.get_record("alpha").await.unwrap().value;
            if v["sample"] != 1 {
                assert_eq!(v, json!({"sample":3,"milliwatts":422000}));
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
        drop(child.stdin.take());
        assert!(child.wait().await.unwrap().success());
    })
    .await
    .unwrap();
}
