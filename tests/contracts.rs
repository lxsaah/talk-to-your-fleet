use aimdb_data_contracts::MigrationStep;
use fleet_contracts::*;
#[test]
fn migration() {
    let v = PowerReadingV1 {
        sample: 42,
        watts: 420,
    };
    let w = Upgrade::up(v).unwrap();
    assert_eq!(
        w,
        PowerReadingV2 {
            sample: v.sample,
            milliwatts: 420000
        }
    );
    assert_eq!(Upgrade::down(w).unwrap().watts, 420);
    assert!(Upgrade::up(PowerReadingV1 {
        watts: u32::MAX,
        ..v
    })
    .is_err());
    assert!(Upgrade::down(PowerReadingV2 { milliwatts: 1, ..w }).is_err());
}

#[cfg(feature = "sim")]
#[test]
fn simulation_matches_both_versions_across_restarts() {
    use aimdb_data_contracts::Simulatable;
    use fleet_contracts::simulation::PowerParams;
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
