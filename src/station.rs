use crate::contracts::{PowerParams, PowerReadingV1, PowerReadingV2, POWER_V1, POWER_V2, STATIONS};
use aimdb_core::remote::SecurityPolicy;
use aimdb_core::{buffer::BufferCfg, AimDbBuilder};
use aimdb_data_contracts::{SchemaType, SimProfile, SimulatableRegistrarExt};
use aimdb_tcp_connector::TcpServer;
use aimdb_tokio_adapter::net::TokioTcpListener;
use aimdb_tokio_adapter::{TokioAdapter, TokioRecordRegistrarExt};
use aimdb_uds_connector::UdsServer;
use rand::{rngs::SmallRng, SeedableRng};
use std::sync::Arc;

pub async fn run(
    name: &str,
    version: u32,
    generation: u32,
    listener: TokioTcpListener,
    remote: UdsServer,
) -> anyhow::Result<()> {
    let Some(index) = STATIONS.iter().position(|s| *s == name) else {
        anyhow::bail!("unknown station")
    };
    let mut builder = AimDbBuilder::new()
        .runtime(Arc::new(TokioAdapter::new()?))
        .instance_name(name.to_owned())
        .with_connector(remote)
        .with_connector(TcpServer::new(listener).security_policy(SecurityPolicy::read_only()));

    let profile = SimProfile {
        interval_ms: 1000,
        params: PowerParams {
            base_watts: [420, 315, 280][index],
            generation,
        },
    };
    let rng = SmallRng::seed_from_u64(0);
    match version {
        PowerReadingV1::VERSION => builder.configure(POWER_V1, |record| {
            record
                .buffer(BufferCfg::SingleLatest)
                .with_remote_access()
                .simulate(profile, rng);
        }),
        PowerReadingV2::VERSION => builder.configure(POWER_V2, |record| {
            record
                .buffer(BufferCfg::SingleLatest)
                .with_remote_access()
                .simulate(profile, rng);
        }),
        _ => anyhow::bail!("unsupported schema version"),
    };
    builder.run().await?;
    Ok(())
}
