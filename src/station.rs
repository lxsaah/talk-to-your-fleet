use crate::{
    contracts::{PowerReadingV1, PowerReadingV2, WattsToMilliwatts, POWER_V1, POWER_V2, STATIONS},
    transport::FleetTcp,
};
use aimdb_core::{buffer::BufferCfg, AimDbBuilder};
use aimdb_data_contracts::{link_codecs::Json, LinkCodecBuilderExt, MigrationStep, SchemaType};
use aimdb_tokio_adapter::{TokioAdapter, TokioRecordRegistrarExt};
use aimdb_uds_connector::UdsServer;
use std::sync::Arc;

pub async fn run(
    name: &str,
    version: u32,
    generation: u32,
    address: &str,
    remote: UdsServer,
) -> anyhow::Result<()> {
    let Some(index) = STATIONS.iter().position(|s| *s == name) else {
        anyhow::bail!("unknown station")
    };
    let route = format!("tcp://{name}");
    let mut builder = AimDbBuilder::new()
        .runtime(Arc::new(TokioAdapter::new()?))
        .instance_name(name.to_owned())
        .with_connector(remote)
        .with_connector(FleetTcp::Publish {
            address: address.to_owned(),
            version,
        });

    match version {
        PowerReadingV1::VERSION => builder.configure(POWER_V1, |record| {
            record
                .buffer(BufferCfg::SingleLatest)
                .with_remote_access()
                .source(move |ctx, producer| async move {
                    for tick in 0..=u32::MAX {
                        producer.produce(simulate(index, generation, tick));
                        ctx.time().sleep_secs(1).await;
                    }
                })
                .link_to(&route)
                .with_link_codec(Json)
                .finish();
        }),
        PowerReadingV2::VERSION => builder.configure(POWER_V2, |record| {
            record
                .buffer(BufferCfg::SingleLatest)
                .with_remote_access()
                .source(move |ctx, producer| async move {
                    for tick in 0..=u32::MAX {
                        let reading = simulate(index, generation, tick);
                        producer.produce(
                            WattsToMilliwatts::up(reading)
                                .expect("simulated watts fit in milliwatts"),
                        );
                        ctx.time().sleep_secs(1).await;
                    }
                })
                .link_to(&route)
                .with_link_codec(Json)
                .finish();
        }),
        _ => anyhow::bail!("unsupported schema version"),
    };
    builder.run().await?;
    Ok(())
}

fn simulate(index: usize, generation: u32, tick: u32) -> PowerReadingV1 {
    let base = [420, 315, 280][index];
    let watts = base + [0, 2, 1, -1, -2, 0][tick as usize % 6];
    PowerReadingV1 {
        sample: (u64::from(generation) << 32) | u64::from(tick),
        watts: watts as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sequence() {
        assert_eq!(
            (0..7).map(|t| simulate(0, 1, t).watts).collect::<Vec<_>>(),
            [420, 422, 421, 419, 418, 420, 420]
        );
        assert!(simulate(0, 2, 0).sample > simulate(0, 1, u32::MAX).sample);
    }
}
