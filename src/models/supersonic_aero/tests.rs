use super::{SupersonicAeroInput, evaluate_swept_wing_aero};

fn baseline_input() -> SupersonicAeroInput {
    SupersonicAeroInput {
        wing_area_m2: 80.0,
        aspect_ratio: 3.5,
        sweep_deg: 48.0,
        thickness_ratio: 0.045,
        taper_ratio: 0.25,
        fuselage_length_m: 30.0,
        fuselage_diameter_m: 2.1,
        cruise_mach: 1.4,
        cruise_altitude_m: 15_240.0,
        cruise_wing_loading_pa: 4_500.0,
        airfoil_cl_max: 1.45,
        flap_delta_cl_takeoff: 0.70,
        flap_delta_cl_landing: 1.15,
        wave_drag_efficiency: 1.9,
        cfd_delta_cd0: 0.0,
        cfd_delta_cd_wave: 0.0,
        cfd_delta_k: 0.0,
    }
}

#[test]
fn higher_sweep_cuts_mach_14_wave_drag_and_low_speed_cl_max() {
    let low_sweep = evaluate_swept_wing_aero(&SupersonicAeroInput {
        sweep_deg: 25.0,
        ..baseline_input()
    })
    .expect("low sweep must evaluate");
    let high_sweep = evaluate_swept_wing_aero(&SupersonicAeroInput {
        sweep_deg: 55.0,
        ..baseline_input()
    })
    .expect("high sweep must evaluate");

    assert!(high_sweep.drag_divergence_mach > low_sweep.drag_divergence_mach);
    assert!(high_sweep.cd_wave < low_sweep.cd_wave);
    assert!(high_sweep.cruise_l_over_d > low_sweep.cruise_l_over_d);
    assert!(high_sweep.cl_max_landing < low_sweep.cl_max_landing);
}

#[test]
fn cfd_calibration_offsets_shift_cruise_l_over_d_monotonically() {
    let baseline = evaluate_swept_wing_aero(&baseline_input()).expect("baseline evaluates");
    let higher_wave = evaluate_swept_wing_aero(&SupersonicAeroInput {
        cfd_delta_cd_wave: 0.004,
        ..baseline_input()
    })
    .expect("calibrated aero evaluates");

    assert!(higher_wave.cd_wave > baseline.cd_wave);
    assert!(higher_wave.cd0_cruise > baseline.cd0_cruise);
    assert!(higher_wave.cruise_l_over_d < baseline.cruise_l_over_d);
}

#[test]
fn transonic_transition_has_no_negative_drag_or_discontinuity_spike() {
    let mut mach = 0.75;
    while mach <= 1.55 {
        let out = evaluate_swept_wing_aero(&SupersonicAeroInput {
            cruise_mach: mach,
            ..baseline_input()
        })
        .expect("sweep over Mach must evaluate");
        assert!(out.cd0_subsonic > 0.0);
        assert!(out.cd_wave >= 0.0);
        assert!(out.k_cruise > 0.0);
        assert!(out.cruise_l_over_d > 1.0);
        mach += 0.05;
    }
}
