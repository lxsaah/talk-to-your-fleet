use aimdb_data_contracts::{Key, MigrationError, MigrationStep, SchemaType};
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

// AimX streams the record value. Both shapes reject unknown fields, so a
// payload carrying both units cannot silently match the first variant.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum IncomingPowerReading {
    Watts(PowerReadingV1),
    Milliwatts(PowerReadingV2),
}

impl PowerReadingV1 {
    pub fn new(generation: u32, tick: u32, watts: u32) -> Self {
        Self {
            sample: (u64::from(generation) << 32) | u64::from(tick),
            watts,
        }
    }
}

#[cfg(feature = "sim")]
pub mod simulation {
    use super::*;
    use aimdb_data_contracts::Simulatable;
    #[derive(Clone, Default)]
    pub struct PowerParams {
        pub base_watts: u32,
        pub generation: u32,
    }

    impl PowerParams {
        fn next(&self, previous: Option<u64>) -> PowerReadingV1 {
            // The high 32 bits identify this process, the low 32 count its readings.
            let tick = previous.map_or(0, |id| (id as u32).checked_add(1).expect("tick exhausted"));
            const OFFSETS: [i32; 6] = [0, 2, 1, -1, -2, 0];
            let offset = OFFSETS[tick as usize % OFFSETS.len()];
            PowerReadingV1::new(
                self.generation,
                tick,
                self.base_watts.saturating_add_signed(offset),
            )
        }
    }

    impl Simulatable for PowerReadingV1 {
        type Params = PowerParams;
        fn simulate<R: rand::Rng>(
            params: &PowerParams,
            previous: Option<&Self>,
            _: &mut R,
            _: u64,
        ) -> Self {
            params.next(previous.map(|v| v.sample))
        }
    }

    impl Simulatable for PowerReadingV2 {
        type Params = PowerParams;
        fn simulate<R: rand::Rng>(
            params: &PowerParams,
            previous: Option<&Self>,
            _: &mut R,
            _: u64,
        ) -> Self {
            WattsToMilliwatts::up(params.next(previous.map(|v| v.sample)))
                .expect("simulated watts fit in milliwatts")
        }
    }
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
    }

    #[cfg(feature = "sim")]
    #[test]
    fn simulation_matches_both_versions_across_restarts() {
        use super::simulation::PowerParams;
        use aimdb_data_contracts::Simulatable;
        use rand::{rngs::SmallRng, SeedableRng};
        let mut rng = SmallRng::seed_from_u64(42);
        let mut ids = std::collections::HashSet::new();
        for (generation, base_watts) in [420, 315, 280, 420].into_iter().enumerate() {
            let params = PowerParams {
                base_watts,
                generation: generation as u32 + 1,
            };
            let mut old = None;
            let mut new = None;
            for (tick, delta) in [0, 2, 1, -1, -2, 0, 0].into_iter().enumerate() {
                let v1 = PowerReadingV1::simulate(&params, old.as_ref(), &mut rng, 0);
                let v2 = PowerReadingV2::simulate(&params, new.as_ref(), &mut rng, 1234);
                assert_eq!(v1.watts, base_watts.checked_add_signed(delta).unwrap());
                assert_eq!(v2.milliwatts, 1000 * v1.watts);
                assert_eq!(v2.sample, v1.sample);
                assert_eq!(
                    v1.sample,
                    (u64::from(params.generation) << 32) + tick as u64
                );
                assert!(ids.insert(v1.sample));
                old = Some(v1);
                new = Some(v2);
            }
        }
    }
}
