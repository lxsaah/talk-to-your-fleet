use crate::contracts::{
    hub_keys, IncomingPowerReading, PowerReadingV1, PowerReadingV2, WattsToMilliwatts, POWER,
};
use aimdb_core::{
    buffer::BufferCfg, session::ClientConfig, AimDbBuilder, IngestError, IngestValue,
};
use aimdb_data_contracts::{MigrationStep, SchemaType};
use aimdb_tcp_connector::TcpClient;
use aimdb_tokio_adapter::{net::TokioNet, TokioAdapter, TokioRecordRegistrarExt};
use aimdb_uds_connector::UdsServer;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

pub async fn run(remote: UdsServer, ports: [u16; 3]) -> anyhow::Result<()> {
    let mut builder = AimDbBuilder::new()
        .runtime(Arc::new(TokioAdapter::new()?))
        .instance_name("hub".to_owned())
        .with_connector(remote);

    for (key, port) in hub_keys().into_iter().zip(ports) {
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
        builder.configure(key, |record| {
            let last = AtomicU64::new(0);
            record
                .buffer(BufferCfg::SingleLatest)
                .with_remote_access()
                .link_from(&format!("{station}://{POWER}"))
                .with_admitting_deserializer(&[PowerReadingV1::VERSION], move |_, _, bytes| {
                    admit(bytes, &last)
                })
                .finish();
        });
    }
    builder.run().await?;
    Ok(())
}

fn admit(bytes: &[u8], last: &AtomicU64) -> Result<IngestValue<PowerReadingV2>, IngestError> {
    let incoming = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let reading = match incoming {
        IncomingPowerReading::Watts(old) => {
            let value = WattsToMilliwatts::up(old).map_err(|e| e.to_string())?;
            IngestValue::upgraded(value, PowerReadingV1::VERSION)
        }
        IncomingPowerReading::Milliwatts(value) => {
            IngestValue::current_version(value, PowerReadingV2::VERSION)
        }
    };
    let sample = reading.value().sample;
    if last.fetch_max(sample, Ordering::Relaxed) >= sample {
        return Err("stale power reading".into());
    }
    Ok(reading)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fresh_unambiguous_readings_advance_the_sample() {
        let last = AtomicU64::new(0);
        let old = admit(br#"{"sample":1,"watts":420}"#, &last).unwrap();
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
            assert!(admit(invalid.as_bytes(), &last).is_err());
            assert_eq!(last.load(Ordering::Relaxed), 1);
        }
        let current = admit(br#"{"sample":2,"milliwatts":315001}"#, &last).unwrap();
        assert_eq!(current.value().milliwatts, 315001);
        assert_eq!(current.outcome().upgraded_from(), None);
    }
}
