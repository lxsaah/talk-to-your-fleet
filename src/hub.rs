use aimdb_client::{endpoint::DEFAULT_SERIAL_BAUD, parse_endpoint, Scheme};
use aimdb_core::{
    buffer::BufferCfg, session::ClientConfig, AimDbBuilder, IngestError, IngestValue,
};
use aimdb_data_contracts::{MigrationStep, SchemaType};
use aimdb_serial_connector::SerialClient;
use aimdb_tcp_connector::TcpClient;
use aimdb_tokio_adapter::{net::TokioNet, TokioAdapter, TokioRecordRegistrarExt};
use aimdb_uds_connector::UdsServer;
use fleet_contracts::{
    IncomingPowerReading, Key, PowerReadingV1, PowerReadingV2, Upgrade, DELTA, DELTA_PORT, HUB,
    POWER,
};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

pub async fn run(remote: UdsServer, ports: [u16; 3], delta: Option<&str>) -> anyhow::Result<()> {
    let mut builder = AimDbBuilder::new()
        .runtime(Arc::new(TokioAdapter::new()?))
        .instance_name("hub".to_owned())
        .with_connector(remote);

    for (key, port) in HUB.into_iter().zip(ports) {
        // Each peer exposes "power". Distinct schemes route alpha://power,
        // beta://power and gamma://power to the right client.
        let station = key.as_ref();
        let client = TcpClient::new(TokioNet::tcp(), "127.0.0.1", port)
            .scheme(station)
            .with_config(ClientConfig {
                max_reconnect_delay: 500,
                ..Default::default()
            });
        builder = builder.with_connector(client);
        mirror(&mut builder, key, &format!("{station}://{POWER}"));
    }
    if let Some(delta) = delta {
        // The hub dials the board and mirrors its `power` record over AimX,
        // so the board needs no host address. Both clients reconnect after
        // a board reset and ping every 2 s, so a reset on a connection that
        // stays open (a USB serial line, a half-open TCP socket) is noticed.
        let endpoint = parse_endpoint(delta)?;
        let link = match endpoint.scheme {
            Scheme::Serial => {
                let baud = endpoint.baud.unwrap_or(DEFAULT_SERIAL_BAUD);
                builder = builder.with_connector(SerialClient::over_port(endpoint.target, baud));
                "serial://power"
            }
            Scheme::Tcp => {
                let (host, port) =
                    aimdb_core::session::split_host_port(&endpoint.target, DELTA_PORT)
                        .map_err(|e| anyhow::anyhow!("invalid delta endpoint: {e}"))?;
                // Unlike SerialClient, TcpClient has no keepalive by default.
                let client =
                    TcpClient::new(TokioNet::tcp(), host, port).with_config(ClientConfig {
                        keepalive_interval: Some(2_000),
                        // The board needs a few seconds for DHCP after a
                        // reset; a short cap reconnects soon after it is back.
                        max_reconnect_delay: 2_000,
                        ..ClientConfig::default()
                    });
                builder = builder.with_connector(client);
                "tcp://power"
            }
            Scheme::Unix => anyhow::bail!("expected TCP or serial endpoint"),
        };
        mirror(&mut builder, DELTA, link);
    }
    builder.run().await?;
    Ok(())
}

fn mirror(builder: &mut AimDbBuilder, key: Key<PowerReadingV2>, link: &str) {
    builder.configure(key, |record| {
        let last = AtomicU64::new(0);
        record
            .buffer(BufferCfg::SingleLatest)
            .with_remote_access()
            .link_from(link)
            .with_admitting_deserializer(&[PowerReadingV1::VERSION], move |_, _, bytes| {
                admit(bytes, &last, key == DELTA)
            })
            .finish();
    });
}

fn admit(
    bytes: &[u8],
    last: &AtomicU64,
    random_boot: bool,
) -> Result<IngestValue<PowerReadingV2>, IngestError> {
    let incoming = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let reading = match incoming {
        IncomingPowerReading::Watts(old) => {
            let value = Upgrade::up(old).map_err(|e| e.to_string())?;
            IngestValue::upgraded(value, PowerReadingV1::VERSION)
        }
        IncomingPowerReading::Milliwatts(value) => {
            IngestValue::current_version(value, PowerReadingV2::VERSION)
        }
    };
    let sample = reading.value().sample;
    // Delta randomizes its boot ID. Only ticks within the same boot are ordered.
    let previous = last.load(Ordering::Relaxed);
    if (!random_boot || previous >> 32 == sample >> 32) && previous >= sample {
        return Err("stale power reading".into());
    }
    last.store(sample, Ordering::Relaxed);
    Ok(reading)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_accepts_a_lower_boot_id_but_rejects_replayed_ticks() {
        let last = AtomicU64::new(3 << 32);
        let first = br#"{"sample":8589934592,"milliwatts":350000}"#;
        let next = br#"{"sample":8589934593,"milliwatts":352000}"#;
        assert!(admit(first, &last, false).is_err());
        assert!(admit(first, &last, true).is_ok());
        assert!(admit(next, &last, true).is_ok());
        assert!(admit(first, &last, true).is_err());
        assert!(admit(next, &last, true).is_err());
    }

    #[test]
    fn only_fresh_unambiguous_readings_advance_the_sample() {
        let last = AtomicU64::new(0);
        let old = admit(br#"{"sample":1,"watts":420}"#, &last, false).unwrap();
        assert_eq!(old.value().milliwatts, 420000);
        assert_eq!(old.outcome().upgraded_from(), Some(1));
        for invalid in [
            r#"{"sample":1,"watts":400}"#,
            r#"{"sample":2,"watts":1,"milliwatts":1000}"#,
            r#"{"sample":2,"watts":4294967295}"#,
            r#"{"sample":2,"milliwatts":500,"version":3}"#,
            r#"{"sample":2,"kilowatts":1}"#,
            "invalid",
        ] {
            assert!(admit(invalid.as_bytes(), &last, false).is_err());
            assert_eq!(last.load(Ordering::Relaxed), 1);
        }
        let current = admit(br#"{"sample":2,"milliwatts":315001}"#, &last, false).unwrap();
        assert_eq!(current.value().milliwatts, 315001);
        assert_eq!(current.outcome().upgraded_from(), None);
    }
}
