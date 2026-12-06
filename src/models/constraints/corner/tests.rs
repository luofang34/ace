use super::{ConstraintSizingInput, jet_thrust_lapse, solve_constraint_sizing};

fn supersonic_bizjet_sizing_input() -> ConstraintSizingInput {
    ConstraintSizingInput {
        mtow_kg: 52_000.0,
        aspect_ratio: 3.6,
        engine_count: 2,
        bypass_ratio: 0.8,
        installation_factor: 0.94,
        cruise_mach: 1.4,
        cruise_altitude_m: 15_240.0,
        cruise_weight_fraction: 0.78,
        landing_weight_fraction: 0.65,
        cd0_cruise: 0.023,
        cd0_subsonic: 0.012,
        k_cruise: 0.24,
        k_subsonic: 0.115,
        cl_max_takeoff: 1.50,
        cl_max_landing: 1.75,
        field_elevation_m: 0.0,
        takeoff_distance_limit_m: 1_900.0,
        landing_distance_limit_m: 1_650.0,
        landing_stall_speed_limit_m_s: 58.0,
        oei_climb_gradient: 0.024,
        wing_loading_min_pa: 2_000.0,
        wing_loading_max_pa: 7_500.0,
        thrust_margin_factor: 1.02,
        wing_loading_margin_factor: 0.99,
    }
}

#[test]
fn thrust_lapse_decreases_with_altitude_and_mach() {
    let sls = jet_thrust_lapse(0.0, 0.0, 0.8, 0.94).expect("sls lapse");
    let to = jet_thrust_lapse(0.0, 0.2, 0.8, 0.94).expect("takeoff lapse");
    let cruise = jet_thrust_lapse(15_240.0, 1.4, 0.8, 0.94).expect("cruise lapse");
    assert!((sls - 0.94).abs() < 1.0e-6);
    assert!(to <= 1.05 && to > 0.85);
    assert!(cruise > 0.15 && cruise < 0.50);
}

#[test]
fn solver_finds_feasible_corner_within_landing_limit() {
    let res =
        solve_constraint_sizing(&supersonic_bizjet_sizing_input()).expect("corner sizing succeeds");
    assert!(res.corner.feasible);
    assert!(res.corner.design_wing_loading_pa <= res.corner.stall_wing_loading_limit_pa);
    assert!(res.corner.design_thrust_to_weight > 0.25 && res.corner.design_thrust_to_weight < 0.70);
    assert!(res.corner.wing_area_m2 > 50.0 && res.corner.wing_area_m2 < 200.0);
    assert_eq!(res.diagram.constraints.len(), 3);
    assert!(res.diagram.constraints.contains_key("cruise"));
    assert!(res.diagram.constraints.contains_key("takeoff"));
    assert!(res.diagram.constraints.contains_key("oei_climb"));
    assert!(res.diagram.feasible_region_mask.iter().any(|&flag| flag));
}

#[test]
fn impossible_landing_limit_marks_corner_infeasible() {
    let res = solve_constraint_sizing(&ConstraintSizingInput {
        wing_loading_min_pa: 5_000.0,
        landing_stall_speed_limit_m_s: 30.0,
        ..supersonic_bizjet_sizing_input()
    })
    .expect("infeasible check returns diagnostic corner cleanly");
    assert!(!res.corner.feasible);
}
