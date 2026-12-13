use aimdb_data_contracts::{
    migration_chain, ContractShape, Key, MigrationError, MigrationStep, SchemaType,
};
use serde::{Deserialize, Serialize};

pub const STATIONS: [&str; 3] = ["alpha", "beta", "gamma"];
pub const POWER: &str = "power";
pub const POWER_V1: Key<PowerReadingV1> = Key::new(POWER);
pub const POWER_V2: Key<PowerReadingV2> = Key::new(POWER);
pub fn hub_keys() -> [Key<PowerReadingV2>; 3] {
    STATIONS.map(Key::new)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerReadingV1 {
    pub sample: u64,
    pub watts: u32,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PowerReadingV2 {
    pub sample: u64,
    pub milliwatts: u32,
}
impl SchemaType for PowerReadingV1 {
    const NAME: &'static str = "power_reading";
}
impl SchemaType for PowerReadingV2 {
    const NAME: &'static str = PowerReadingV1::NAME;
    const VERSION: u32 = 2;
}

pub struct WattsToMilliwatts;
impl MigrationStep for WattsToMilliwatts {
    type Older = PowerReadingV1;
    type Newer = PowerReadingV2;
    const FROM_VERSION: u32 = PowerReadingV1::VERSION;
    const TO_VERSION: u32 = PowerReadingV2::VERSION;
    fn up(v: PowerReadingV1) -> Result<PowerReadingV2, MigrationError> {
        Ok(PowerReadingV2 {
            sample: v.sample,
            milliwatts: v
                .watts
                .checked_mul(1000)
                .ok_or(MigrationError::ConversionFailed("milliwatt overflow"))?,
        })
    }
    fn down(v: PowerReadingV2) -> Result<PowerReadingV1, MigrationError> {
        if v.milliwatts % 1000 != 0 {
            return Err(MigrationError::ConversionFailed("fractional watts"));
        }
        Ok(PowerReadingV1 {
            sample: v.sample,
            watts: v.milliwatts / 1000,
        })
    }
}

impl ContractShape for PowerReadingV1 {}
impl ContractShape for PowerReadingV2 {}
migration_chain! {
    type Current = PowerReadingV2;
    steps { WattsToMilliwatts: PowerReadingV1 => PowerReadingV2 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration() {
        let v = PowerReadingV1 {
            sample: 42,
            watts: 420,
        };
        let w = WattsToMilliwatts::up(v).unwrap();
        assert_eq!(
            w,
            PowerReadingV2 {
                sample: v.sample,
                milliwatts: 420000
            }
        );
        assert_eq!(WattsToMilliwatts::down(w).unwrap().watts, 420);
        assert!(WattsToMilliwatts::up(PowerReadingV1 {
            watts: u32::MAX,
            ..v
        })
        .is_err());
        assert!(WattsToMilliwatts::down(PowerReadingV2 { milliwatts: 1, ..w }).is_err());
        use aimdb_data_contracts::{link_codecs::Json, MigrationChain};
        let payload = serde_json::to_vec(&w).unwrap();
        assert_eq!(PowerReadingV2::migrate_from(2, &payload, &Json).unwrap(), w);
        assert!(PowerReadingV2::migrate_from(3, &payload, &Json).is_err());
        assert!(PowerReadingV2::migrate_from(1, &payload, &Json).is_err());
    }
}
