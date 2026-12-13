use aimdb_data_contracts::{Key, MigrationError, MigrationStep, SchemaType};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

pub const STATIONS: [&str; 3] = ["alpha", "beta", "gamma"];
pub const OLD: Key<V1> = Key::new("power");
pub const NEW: Key<V2> = Key::new("power");
pub const HUB: [Key<V2>; 3] = [Key::new("alpha"), Key::new("beta"), Key::new("gamma")];

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V1 {
    pub sample: u64,
    pub watts: u32,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct V2 {
    pub sample: u64,
    pub milliwatts: u32,
}
impl SchemaType for V1 {
    const NAME: &'static str = "power_reading";
}
impl SchemaType for V2 {
    const NAME: &'static str = V1::NAME;
    const VERSION: u32 = 2;
}

pub struct Upgrade;
impl MigrationStep for Upgrade {
    type Older = V1;
    type Newer = V2;
    const FROM_VERSION: u32 = 1;
    const TO_VERSION: u32 = 2;
    fn up(v: V1) -> Result<V2, MigrationError> {
        Ok(V2 {
            sample: v.sample,
            milliwatts: v
                .watts
                .checked_mul(1000)
                .ok_or(MigrationError::ConversionFailed("milliwatt overflow"))?,
        })
    }
    fn down(v: V2) -> Result<V1, MigrationError> {
        if v.milliwatts % 1000 != 0 {
            return Err(MigrationError::ConversionFailed("fractional watts"));
        }
        Ok(V1 {
            sample: v.sample,
            watts: v.milliwatts / 1000,
        })
    }
}

pub fn simulate(index: usize, generation: u32, tick: u32) -> V1 {
    let base = [420, 315, 280][index];
    let watts = base + [0, 2, 1, -1, -2, 0][tick as usize % 6];
    V1 {
        sample: (u64::from(generation) << 32) | u64::from(tick),
        watts: watts as u32,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub station: String,
    pub version: u32,
    pub payload: serde_json::Value,
}
impl Frame {
    pub fn decode(self) -> Result<(usize, V2)> {
        let Some(i) = STATIONS.iter().position(|s| *s == self.station) else {
            bail!("unknown station")
        };
        let value = match self.version {
            1 => Upgrade::up(serde_json::from_value(self.payload)?)
                .map_err(|e| anyhow::anyhow!("{e}"))?,
            2 => serde_json::from_value(self.payload)?,
            _ => bail!("unsupported version"),
        };
        Ok((i, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration() {
        let v = simulate(0, 1, 0);
        let w = Upgrade::up(v).unwrap();
        assert_eq!(
            w,
            V2 {
                sample: v.sample,
                milliwatts: 420000
            }
        );
        assert_eq!(Upgrade::down(w).unwrap().watts, 420);
        assert!(Upgrade::up(V1 {
            watts: u32::MAX,
            ..v
        })
        .is_err());
        assert!(Upgrade::down(V2 { milliwatts: 1, ..w }).is_err());
        let frame = |version| Frame {
            station: "beta".into(),
            version,
            payload: serde_json::to_value(w).unwrap(),
        };
        assert_eq!(frame(2).decode().unwrap(), (1, w));
        assert!(frame(3).decode().is_err());
        assert!(frame(1).decode().is_err());
    }
    #[test]
    fn sequence() {
        assert_eq!(
            (0..7).map(|t| simulate(0, 1, t).watts).collect::<Vec<_>>(),
            [420, 422, 421, 419, 418, 420, 420]
        );
        assert!(simulate(0, 2, 0).sample > simulate(0, 1, u32::MAX).sample);
    }
}
