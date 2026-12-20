//! The data contracts of the fleet, shared by every station and the hub.
//!
//! The host binary and the STM32 firmware both depend on this crate, so all
//! stations declare and serialize the same `power_reading` versions, and the
//! hub upgrades them with the same `MigrationStep`. It is `no_std` so the
//! firmware can use it unchanged.

#![no_std]

use aimdb_data_contracts::MigrationError;
pub use aimdb_data_contracts::{Key, MigrationStep, SchemaType};
use serde::{Deserialize, Serialize};

/// The host stations, in hub record order.
pub const STATIONS: [&str; 3] = ["alpha", "beta", "gamma"];
/// Base readings in watts: alpha, beta, gamma.
pub const BASE_WATTS: [u32; 3] = [420, 315, 280];
/// Delta's base reading in watts (the STM32 station).
pub const DELTA_BASE_WATTS: u32 = 350;
/// Delta's AimX TCP port.
pub const DELTA_PORT: u16 = 7001;
/// Sample generations stay below 2^21, so `generation << 32 | tick` is exact
/// in JSON clients (2^53). Delta uses the upper half of the range.
pub const GENERATION_LIMIT: u32 = 1 << 20;

/// Every station's `power` record, as v1 or v2 depending on its schema.
pub const POWER: &str = "power";
pub const POWER_V1: Key<PowerReadingV1> = Key::new(POWER);
pub const POWER_V2: Key<PowerReadingV2> = Key::new(POWER);
/// The hub's normalized records, one per host station.
pub const HUB: [Key<PowerReadingV2>; 3] = [
    Key::new(STATIONS[0]),
    Key::new(STATIONS[1]),
    Key::new(STATIONS[2]),
];
/// The hub's mirror of delta's `power` record.
pub const DELTA: Key<PowerReadingV2> = Key::new("delta");

/// `power_reading@1`: power in watts.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PowerReadingV1 {
    pub sample: u64,
    pub watts: u32,
}

/// `power_reading@2`: power in milliwatts.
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

/// v1 → v2: watts × 1000, with the sample ID preserved.
pub struct Upgrade;
impl MigrationStep for Upgrade {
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
    use aimdb_data_contracts::SimProfile;
    pub use aimdb_data_contracts::{Simulatable, SimulatableRegistrarExt};
    use rand::{rngs::SmallRng, SeedableRng};

    pub fn power(base_watts: u32, generation: u32) -> (SimProfile<PowerParams>, SmallRng) {
        (
            SimProfile {
                interval_ms: 1000,
                params: PowerParams {
                    base_watts,
                    generation,
                },
            },
            SmallRng::seed_from_u64(0),
        )
    }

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
            let watts = self
                .base_watts
                .saturating_add_signed(OFFSETS[tick as usize % 6]);
            PowerReadingV1::new(self.generation, tick, watts)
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
            Upgrade::up(params.next(previous.map(|v| v.sample)))
                .expect("simulated watts fit in milliwatts")
        }
    }
}
