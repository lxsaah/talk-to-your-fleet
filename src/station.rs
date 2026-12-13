use crate::contracts::{PowerReadingV1, PowerReadingV2, POWER_V1, POWER_V2};
use aimdb_core::remote::SecurityPolicy;
use aimdb_core::{buffer::BufferCfg, AimDbBuilder};
use aimdb_data_contracts::SchemaType;
use aimdb_tcp_connector::TcpServer;
use aimdb_tokio_adapter::net::TokioTcpListener;
use aimdb_tokio_adapter::{TokioAdapter, TokioRecordRegistrarExt};
use aimdb_uds_connector::UdsServer;
use std::sync::Arc;
#[cfg(feature = "sim")]
use {
    crate::contracts::{simulation::PowerParams, STATIONS},
    aimdb_data_contracts::{SimProfile, SimulatableRegistrarExt},
    rand::{rngs::SmallRng, SeedableRng},
};
#[cfg(not(feature = "sim"))]
use {
    crate::{contracts::WattsToMilliwatts, sensor::PowerSensor},
    aimdb_data_contracts::MigrationStep,
};

pub async fn run(
    name: &str,
    version: u32,
    generation: u32,
    listener: TokioTcpListener,
    remote: UdsServer,
) -> anyhow::Result<()> {
    let mut builder = AimDbBuilder::new()
        .runtime(Arc::new(TokioAdapter::new()?))
        .instance_name(name.to_owned())
        .with_connector(remote)
        .with_connector(TcpServer::new(listener).security_policy(SecurityPolicy::read_only()));

    #[cfg(feature = "sim")]
    let (profile, rng) = {
        let Some(index) = STATIONS.iter().position(|s| *s == name) else {
            anyhow::bail!("unknown station")
        };
        let profile = SimProfile {
            interval_ms: 1000,
            params: PowerParams {
                base_watts: [420, 315, 280][index],
                generation,
            },
        };
        (profile, SmallRng::seed_from_u64(0))
    };
    #[cfg(not(feature = "sim"))]
    let sensor = PowerSensor::open(name, generation).await?;

    match version {
        PowerReadingV1::VERSION => builder.configure(POWER_V1, |record| {
            record.buffer(BufferCfg::SingleLatest).with_remote_access();

            #[cfg(feature = "sim")]
            record.simulate(profile, rng);
            #[cfg(not(feature = "sim"))]
            record.source(move |_, producer| sensor.run(move |reading| producer.produce(reading)));
        }),
        PowerReadingV2::VERSION => builder.configure(POWER_V2, |record| {
            record.buffer(BufferCfg::SingleLatest).with_remote_access();

            #[cfg(feature = "sim")]
            record.simulate(profile, rng);
            #[cfg(not(feature = "sim"))]
            record.source(move |_, producer| {
                sensor.run(move |reading| {
                    if let Ok(value) = WattsToMilliwatts::up(reading) {
                        producer.produce(value);
                    }
                })
            });
        }),
        _ => anyhow::bail!("unsupported schema version"),
    };
    builder.run().await?;
    Ok(())
}
