use aimdb_core::remote::SecurityPolicy;
use aimdb_core::{buffer::BufferCfg, AimDbBuilder};
use aimdb_data_contracts::SchemaType;
use aimdb_tcp_connector::TcpServer;
use aimdb_tokio_adapter::net::TokioTcpListener;
use aimdb_tokio_adapter::{TokioAdapter, TokioRecordRegistrarExt};
use aimdb_uds_connector::UdsServer;
#[cfg(feature = "sim")]
use fleet_contracts::{
    simulation::{self, SimulatableRegistrarExt},
    BASE_WATTS, STATIONS,
};
use fleet_contracts::{PowerReadingV1, PowerReadingV2, POWER_V1, POWER_V2};
use std::sync::Arc;
#[cfg(not(feature = "sim"))]
use {crate::sensor::PowerSensor, aimdb_data_contracts::MigrationStep, fleet_contracts::Upgrade};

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
        simulation::power(BASE_WATTS[index], generation)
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
                    if let Ok(value) = Upgrade::up(reading) {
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
