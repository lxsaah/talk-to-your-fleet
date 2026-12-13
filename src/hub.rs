use crate::{
    contracts::{hub_keys, PowerReadingV1, PowerReadingV2},
    transport::{FleetTcp, Frame},
};
use aimdb_core::{buffer::BufferCfg, AimDbBuilder, IngestError, IngestValue};
use aimdb_data_contracts::{link_codecs::Json, MigrationChain, SchemaType};
use aimdb_tokio_adapter::{TokioAdapter, TokioRecordRegistrarExt};
use aimdb_uds_connector::UdsServer;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tokio::net::TcpListener;

pub async fn run(remote: UdsServer) -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    println!("{}", listener.local_addr()?);
    let mut builder = AimDbBuilder::new()
        .runtime(Arc::new(TokioAdapter::new()?))
        .instance_name("hub".to_owned())
        .with_connector(remote)
        .with_connector(FleetTcp::Listen(Arc::new(listener)));

    for key in hub_keys() {
        builder.configure(key, |record| {
            let last = AtomicU64::new(0);
            record
                .buffer(BufferCfg::SingleLatest)
                .with_remote_access()
                .link_from(&format!("tcp://{}", key.as_ref()))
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
    let frame: Frame = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let reading =
        PowerReadingV2::migrate_from(frame.version, frame.payload.get().as_bytes(), &Json)
            .map_err(|e| e.to_string())?;
    if last.fetch_max(reading.sample, Ordering::Relaxed) >= reading.sample {
        return Err("stale power reading".into());
    }
    if frame.version == PowerReadingV2::VERSION {
        Ok(IngestValue::current_version(reading, frame.version))
    } else {
        Ok(IngestValue::upgraded(reading, frame.version))
    }
}
