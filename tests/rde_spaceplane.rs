//! End-to-end verification of the RDE-RBCC spaceplane synthesis plugins, isolator
//! unstart gating, native `ace-cfd` reactive detonation calibration loop, and
//! `ace-export` `VerifiedSyspack` (`SystemKind::Spaceplane`) package generation.
#![cfg(test)]

use std::error::Error;
use std::path::PathBuf;

use ace_cfd_orchestrator::{
    DetonationFuel, DetonationSpec, FidelityTarget, FluidProblemSpec, FreestreamState,
    GasCompositionKind, GeometrySpec, PhysicsFlags, WallThermalBoundary, execute_or_bundle,
};
use ace_export::{
    RdeSpaceplaneExportSpec, compile_rde_spaceplane_to_syspack, write_syspack_to_dir,
};
use aircraft_concept_explorer::RdeCfdCalibration;
use assert_cmd::cargo::cargo_bin_cmd;
use glam::DVec3;
use mbd_core::ComponentId;
use mbd_systems::fluid::TankId;
use mbd_systems::propulsion::{InletIsolatorSpec, RdeCombustorSpec, RdeRbccSpec};
use serde_json::Value;

fn example_file(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples/rde-spaceplane")
        .join(name)
}

fn value_metric(report: &Value, parameter: &str) -> Result<f64, Box<dyn Error>> {
    report["snapshot"]["values"][parameter]["quantity"]["value"]
        .as_f64()
        .ok_or_else(|| format!("missing synthesized value for {parameter}").into())
}

#[test]
fn nominal_rde_spaceplane_example_closes_with_positive_margins() -> Result<(), Box<dyn Error>> {
    let out = cargo_bin_cmd!("aex")
        .arg("synthesize")
        .arg(example_file("vehicle.json"))
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .clone();
    let report: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(report["completed"].as_bool(), Some(true));
    assert_eq!(
        report["assessment"]["violations"]
            .as_array()
            .map(|v| v.len()),
        Some(0),
        "unexpected hard requirement violations: {}",
        report["assessment"]["violations"]
    );
    let gtow = value_metric(&report, "ascent.gtow")?;
    let margin = value_metric(&report, "rde.isolator_unstart_margin")?;
    let cool = value_metric(&report, "rde.regen_cooling_ratio")?;
    let feasible = value_metric(&report, "ascent.closure_feasible")?;
    assert!(feasible > 0.5);
    assert!(margin > 0.10, "isolator unstart margin={margin}");
    assert!(cool <= 0.95, "regen cooling ratio={cool}");
    assert!(gtow > 20_000.0 && gtow < 150_000.0, "gtow={gtow}");
    Ok(())
}

#[test]
fn overfueled_rde_trips_isolator_unstart_requirement() -> Result<(), Box<dyn Error>> {
    let out = cargo_bin_cmd!("aex")
        .arg("synthesize")
        .arg(example_file("vehicle.json"))
        .args([
            "--set",
            "rde.equivalence_ratio=2.2 1",
            "--set",
            "rde.isolator_l_over_h=2.5 1",
            "--format",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let report: Value = serde_json::from_slice(&out.stdout)?;
    let margin = value_metric(&report, "rde.isolator_unstart_margin")?;
    assert!(
        margin <= 0.0,
        "expected negative isolator margin, got {margin}"
    );
    let violations = report["assessment"]["violations"]
        .as_array()
        .ok_or("missing violations array")?;
    assert!(
        !violations.is_empty(),
        "expected hard requirement violation under isolator unstart"
    );
    Ok(())
}

#[test]
fn closed_loop_cfd_calibration_resynthesis_and_syspack_export() -> Result<(), Box<dyn Error>> {
    let tmp = tempfile::tempdir()?;
    // 1. Run live native ace-cfd 2D unwrapped RDE detonation through ace-cfd-orchestrator
    let rde_spec = FluidProblemSpec {
        name: "spaceplane_rde_cal".into(),
        geometry: GeometrySpec::AnnularRde2DUnwrapped {
            circumference_m: 0.16,
            axial_length_m: 0.06,
            azimuthal_cells: 24,
            axial_cells: 10,
        },
        freestream: FreestreamState {
            speed_m_s: 1_200.0,
            density_kg_m3: 0.65,
            pressure_pa: 65_000.0,
            temperature_k: 420.0,
            viscosity_pa_s: 2.3e-5,
            conductivity_w_m_k: 0.032,
            gas_constant_j_kg_k: 287.058,
            gamma: 1.38,
            mean_free_path_m: None,
            gas: GasCompositionKind::EarthAir,
        },
        wall: WallThermalBoundary::Adiabatic,
        physics: PhysicsFlags {
            unsteady: true,
            non_equilibrium_chemistry: true,
            reactive_detonation: true,
            ..PhysicsFlags::default()
        },
        fidelity: FidelityTarget::Verification,
        detonation: Some(DetonationSpec {
            fuel: DetonationFuel::Hydrogen,
            equivalence_ratio: 0.85,
            plenum_pressure_pa: 6.5e5,
            plenum_temperature_k: 450.0,
            injector_area_ratio: 0.45,
            back_pressure_pa: 95_000.0,
        }),
    };
    let manifest = execute_or_bundle(&rde_spec, &tmp.path().join("cfd"), true)?;
    assert!(manifest.summary.executed_live);
    let obs_eap = manifest
        .summary
        .eap_gain_ratio
        .ok_or("missing CFD EAP gain")?;

    // 2. Assimilate CFD diagnostics into calibrated ROM parameters via RdeCfdCalibration
    let baseline_rbcc = RdeRbccSpec {
        site: ComponentId(0),
        mount_offset_local_m: DVec3::new(-4.0, 0.0, 0.0),
        thrust_axis_local: DVec3::X,
        inlet: InletIsolatorSpec {
            capture_area_m2: 2.8,
            design_mach: 5.5,
            min_start_mach: 1.7,
            isolator_length_to_height: 9.5,
            aoa_distortion_limit_rad: 12.0_f64.to_radians(),
            spillage_drag_coeff: 0.42,
            unstart_moment_arm_m: DVec3::ZERO,
        },
        combustor: RdeCombustorSpec {
            annulus_area_m2: 0.55,
            nozzle_area_ratio: 6.5,
            eap_gain_coeff: 0.45,
            combustion_efficiency: 0.94,
            isolator_unstart_factor: 1.0,
            wall_area_m2: 9.2,
            wall_stanton: 2.6e-3,
            max_regen_fuel_temp_k: 950.0,
            sern_lift_fraction: 0.08,
            sern_pitch_arm_m: 3.5,
            ejector_rocket_thrust_n: 360_000.0,
            rocket_isp_vac_s: 445.0,
            rocket_isp_sl_s: 380.0,
            rocket_o_f_ratio: 6.0,
        },
        fuel_tank: TankId(0),
        oxidizer_tank: Some(TankId(1)),
        min_oxidizer_mass_fraction: 0.12,
        spool_tau_s: 0.08,
    };
    let cfd_diag = ace_cfd::ugkwp3d::RdeDiagnostics {
        time_s: 1.0e-4,
        steps: 45,
        max_pressure_pa: manifest.summary.max_wall_pressure_pa.unwrap_or(1.5e6),
        max_temperature_k: 2_900.0,
        peak_heat_release_w_m3: 8.0e11,
        detonation_wave_speed_m_s: manifest
            .summary
            .detonation_wave_speed_m_s
            .unwrap_or(1_920.0),
        cj_speed_ratio: 0.97,
        eap_pa: obs_eap * 3.0e5,
        eap_gain_ratio: obs_eap,
        net_thrust_n: 450.0,
        effective_isp_s: 2_800.0,
        blocked_injector_fraction: manifest.summary.blocked_injector_fraction.unwrap_or(0.25),
        peak_wall_heat_flux_w_m2: manifest.summary.stagnation_heat_flux_w_m2.unwrap_or(3.2e6),
        shock_train_front_x_m: 0.14,
        inlet_unstarted: manifest.summary.inlet_unstarted.unwrap_or(false),
        max_species_balance_err: 1.0e-15,
    };
    let cal = RdeCfdCalibration::assimilate(&baseline_rbcc, &cfd_diag, 2.5e6, 480.0);

    // 3. Re-run vehicle synthesis with calibrated overrides and export VerifiedSyspack
    let out = cargo_bin_cmd!("aex")
        .arg("synthesize")
        .arg(example_file("vehicle.json"))
        .args([
            "--set",
            &format!("rde.eap_gain_coeff={:.4} 1", cal.eap_gain_coeff),
            "--set",
            &format!("rde.wall_stanton={:.6} 1", cal.wall_stanton),
            "--set",
            &format!(
                "rde.isolator_unstart_factor={:.4} 1",
                cal.isolator_unstart_factor
            ),
            "--format",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let report: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(report["completed"].as_bool(), Some(true));

    let pkg = compile_rde_spaceplane_to_syspack(&RdeSpaceplaneExportSpec {
        id: "rde_waverider_x1".into(),
        name: "RDE RBCC Spaceplane X-1".into(),
        version: "0.1.0".into(),
        dry_mass_kg: 18_500.0,
        lh2_mass_kg: value_metric(&report, "ascent.lh2_mass")?,
        lox_mass_kg: value_metric(&report, "ascent.lox_mass")?,
        payload_mass_kg: 1_500.0,
        capture_area_m2: 2.8,
        design_mach: 5.5,
        min_start_mach: 1.7,
        isolator_length_to_height: 9.5,
        aoa_distortion_limit_rad: 12.0_f64.to_radians(),
        spillage_drag_coeff: 0.42,
        annulus_area_m2: 0.55,
        nozzle_area_ratio: 6.5,
        eap_gain_coeff: cal.eap_gain_coeff,
        combustion_efficiency: 0.94,
        isolator_unstart_factor: cal.isolator_unstart_factor,
        wall_area_m2: 9.2,
        wall_stanton: cal.wall_stanton,
        ejector_rocket_thrust_n: 360_000.0,
        rocket_isp_vac_s: 445.0,
        rocket_isp_sl_s: 380.0,
        rocket_o_f_ratio: 6.0,
        nose_radius_m: 0.18,
        tps_area_m2: 18.0,
    })?;
    let pkg_dir = tmp.path().join("syspack");
    write_syspack_to_dir(&pkg, &pkg_dir)?;
    let manifest_txt = std::fs::read_to_string(pkg_dir.join("syspack.json"))?;
    let sys: Value = serde_json::from_str(&manifest_txt)?;
    assert_eq!(sys["kind"].as_str(), Some("Spaceplane"));
    assert_eq!(
        sys["subsystems"]["rde_rbcc_engines"]
            .as_array()
            .map(|v| v.len()),
        Some(1)
    );
    assert_eq!(
        sys["subsystems"]["tanks"].as_array().map(|v| v.len()),
        Some(2)
    );
    Ok(())
}
