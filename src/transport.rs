//! The demo's newline-delimited TCP connector. AimDB owns the routes and
//! drives the connector future alongside the record sources.
use aimdb_core::{
    connector::ConnectorBuilder, AimDb, BoxFuture, DbResult, ExactGrammar, InboundDispatch,
    OutboundRoutes,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::timeout,
};
use tokio_util::codec::{FramedRead, LinesCodec};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame<'a> {
    pub station: &'a str,
    pub version: u32,
    #[serde(borrow)]
    pub payload: &'a RawValue,
}

pub enum FleetTcp {
    Publish { address: String, version: u32 },
    Listen(Arc<TcpListener>),
}

impl ConnectorBuilder for FleetTcp {
    fn scheme(&self) -> &str {
        "tcp"
    }

    fn build<'a>(
        &'a self,
        db: &'a AimDb,
    ) -> Pin<Box<dyn Future<Output = DbResult<Vec<BoxFuture>>> + Send + 'a>> {
        Box::pin(async move {
            let task: BoxFuture = match self {
                Self::Publish { address, version } => {
                    let routes = OutboundRoutes::new(db, self.scheme())?;
                    Box::pin(publish(routes, address.clone(), *version))
                }
                Self::Listen(listener) => {
                    let routes = InboundDispatch::new(db, self.scheme(), &ExactGrammar)?;
                    Box::pin(listen(listener.clone(), routes))
                }
            };
            Ok(vec![task])
        })
    }
}

async fn publish(mut routes: OutboundRoutes, address: String, version: u32) {
    let mut socket = None;
    while let Some(message) = routes.next().await {
        let Ok(payload) = serde_json::from_slice(message.payload.as_slice()) else {
            continue;
        };
        let frame = Frame {
            station: message.topic,
            version,
            payload,
        };
        let Ok(mut bytes) = serde_json::to_vec(&frame) else {
            continue;
        };
        bytes.push(b'\n');
        // Retry on the next reading. The station source keeps running offline.
        let send = async {
            if socket.is_none() {
                socket = Some(TcpStream::connect(&address).await?)
            }
            socket.as_mut().unwrap().write_all(&bytes).await
        };
        if !matches!(timeout(Duration::from_millis(750), send).await, Ok(Ok(()))) {
            socket = None;
        }
    }
}

async fn listen(listener: Arc<TcpListener>, routes: InboundDispatch) {
    let slots = Arc::new(Semaphore::new(12));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let routes = routes.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let mut lines = FramedRead::new(stream, LinesCodec::new_with_max_length(4096));
            let mut owner = None;
            while let Ok(Some(Ok(line))) = timeout(Duration::from_secs(5), lines.next()).await {
                let Ok(frame) = serde_json::from_str::<Frame>(&line) else {
                    continue;
                };
                if owner.get_or_insert_with(|| frame.station.to_owned()) != frame.station {
                    break;
                }
                routes.dispatch(frame.station, line.as_bytes());
            }
        });
    }
}
