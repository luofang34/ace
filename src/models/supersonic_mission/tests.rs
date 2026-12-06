use super::{SupersonicMissionInput, evaluate_supersonic_mission};

#[test]
fn mach_14_4200nmi_mission_produces_expected_breguet_fuel_fraction() {
    let input = SupersonicMissionInput {
        mtow_kg: 52_000.0,
        cruise_range_m: 4_200.0 * 1_852.0,
        cruise_mach: 1.4,
        cruise_altitude_m: 15_240.0,
        cruise_l_over_d: 8.4,
        subsonic_l_over_d_max: 13.5,
        cruise_tsfc_kg_n_s: 2.25e-5,
        reserve_tsfc_kg_n_s: 1.90e-5,
        reserve_loiter_time_s: 2_700.0,
        takeoff_weight_fraction: 0.97,
        climb_weight_fraction: 0.945,
        descent_landing_weight_fraction: 0.985,
        trapped_fuel_fraction: 0.03,
    };
    let result = evaluate_supersonic_mission(&input).expect("mission evaluates");
    assert!(result.fuel_fraction > 0.40 && result.fuel_fraction < 0.55);
    assert!(result.cruise_weight_fraction > result.landing_weight_fraction);
    assert!(result.cruise_weight_fraction < 0.90);
}
