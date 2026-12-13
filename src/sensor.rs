//! File-backed input for a meter or sensor driver exporting whole watts.
use crate::contracts::{PowerReadingV1, STATIONS};
use anyhow::{Context, Result};
use std::{path::PathBuf, time::Duration};

pub struct PowerSensor {
    path: PathBuf,
    generation: u32,
}

impl PowerSensor {
    pub async fn open(name: &str, generation: u32) -> Result<Self> {
        anyhow::ensure!(STATIONS.contains(&name), "unknown station");
        let dir = std::env::var_os("TYF_SENSOR_DIR").context(
            "Set TYF_SENSOR_DIR to a directory containing alpha.watts, beta.watts and gamma.watts",
        )?;
        let sensor = Self {
            path: PathBuf::from(dir).join(format!("{name}.watts")),
            generation,
        };
        sensor.read().await?;
        Ok(sensor)
    }

    async fn read(&self) -> Result<u32> {
        let text = tokio::fs::read_to_string(&self.path)
            .await
            .with_context(|| format!("Cannot read {}", self.path.display()))?;
        text.trim()
            .parse()
            .with_context(|| format!("Expected whole watts in {}", self.path.display()))
    }

    pub async fn run(self, publish: impl Fn(PowerReadingV1)) {
        for tick in 0..=u32::MAX {
            // A failed poll must not give an old reading a fresh sample ID.
            if let Ok(watts) = self.read().await {
                publish(PowerReadingV1::new(self.generation, tick, watts));
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}
