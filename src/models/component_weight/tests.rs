use super::{ComponentWeightInput, evaluate_component_weight};

fn baseline_input() -> ComponentWeightInput {
    ComponentWeightInput {
        mtow_kg: 50_000.0,
        wing_area_m2: 95.0,
        aspect_ratio: 3.6,
        sweep_deg: 48.0,
        thickness_ratio: 0.045,
        taper_ratio: 0.25,
        fuselage_length_m: 30.0,
        fuselage_diameter_m: 2.15,
        required_sea_level_thrust_n: 215_000.0,
        engine_count: 2,
        fuel_mass_kg: 23_500.0,
        payload_mass_kg: 1_400.0,
        passenger_count: 8,
        ultimate_load_factor: 4.5,
        composite_factor: 0.88,
    }
}

#[test]
fn component_weights_sum_to_operating_empty_mass_and_penalize_high_ar_or_sweep() {
    let base = evaluate_component_weight(&baseline_input()).expect("base weights evaluate");
    let summed = base.wing_mass_kg
        + base.fuselage_mass_kg
        + base.tail_mass_kg
        + base.gear_mass_kg
        + base.propulsion_mass_kg
        + base.systems_mass_kg;
    assert!((summed - base.operating_empty_mass_kg).abs() < 1.0e-6);
    assert!(base.closure_feasible);

    let higher_ar = evaluate_component_weight(&ComponentWeightInput {
        aspect_ratio: 5.5,
        ..baseline_input()
    })
    .expect("higher AR evaluates");
    assert!(higher_ar.wing_mass_kg > base.wing_mass_kg);

    let higher_sweep = evaluate_component_weight(&ComponentWeightInput {
        sweep_deg: 58.0,
        ..baseline_input()
    })
    .expect("higher sweep evaluates");
    assert!(higher_sweep.wing_mass_kg > base.wing_mass_kg);
}
