//! Integration tests for reactive detonation and coupled inlet–isolator–RDE routing & live solving.

use ace_cfd_orchestrator::{
    DetonationFuel, DetonationSpec, FidelityTarget, FluidProblemSpec, FreestreamState,
    GasCompositionKind, GeometrySpec, PhysicsFlags, SolverBackendId, WallThermalBoundary,
    execute_or_bundle,
};

fn combustor_freestream() -> FreestreamState {
    FreestreamState {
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
    }
}

#[test]
fn routes_and_executes_unwrapped_rde_with_eilmer_or_openfoam_oracle() {
    let tmp = tempfile::tempdir().unwrap();
    let spec = FluidProblemSpec {
        name: "annular_rde_2d".into(),
        geometry: GeometrySpec::AnnularRde2DUnwrapped {
            circumference_m: 0.16,
            axial_length_m: 0.06,
            azimuthal_cells: 24,
            axial_cells: 10,
        },
        freestream: combustor_freestream(),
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
            equivalence_ratio: 1.0,
            plenum_pressure_pa: 6.5e5,
            plenum_temperature_k: 450.0,
            injector_area_ratio: 0.45,
            back_pressure_pa: 95_000.0,
        }),
    };
    let manifest = execute_or_bundle(&spec, tmp.path(), true).unwrap();
    assert_eq!(manifest.routing.primary, SolverBackendId::AceUgksNative);
    assert!(matches!(
        manifest.routing.cross_check,
        Some(SolverBackendId::Eilmer4 | SolverBackendId::OpenFoam)
    ));
    assert!(manifest.summary.executed_live);
    assert!(manifest.summary.eap_gain_ratio.is_some());
    assert!(manifest.summary.max_wall_pressure_pa.is_some());
    assert!(tmp.path().join("annular_rde_2d_rde2d.vtu").is_file());
    let cross_dir = tmp.path().join("cross_check");
    assert!(
        cross_dir.join("udf-inflow.lua").is_file()
            || cross_dir.join("constant/dynamicMeshDict").is_file()
    );
}

#[test]
fn routes_and_executes_coupled_inlet_isolator_rde_and_emits_bundles() {
    let tmp = tempfile::tempdir().unwrap();
    let spec = FluidProblemSpec {
        name: "coupled_iso_rde".into(),
        geometry: GeometrySpec::InletIsolatorRdeCoupled {
            isolator_length_m: 0.14,
            combustor_length_m: 0.12,
            channel_height_m: 0.04,
            nx_isolator: 12,
            nx_combustor: 10,
            ny_cells: 4,
        },
        freestream: combustor_freestream(),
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
            equivalence_ratio: 0.9,
            plenum_pressure_pa: 5.5e5,
            plenum_temperature_k: 430.0,
            injector_area_ratio: 0.45,
            back_pressure_pa: 80_000.0,
        }),
    };
    let manifest = execute_or_bundle(&spec, tmp.path(), true).unwrap();
    assert_eq!(manifest.routing.primary, SolverBackendId::AceUgksNative);
    assert_eq!(manifest.routing.cross_check, Some(SolverBackendId::Eilmer4));
    assert!(manifest.summary.executed_live);
    assert!(manifest.summary.inlet_unstarted.is_some());
    assert!(tmp.path().join("coupled_iso_rde_coupled_rde.vtu").is_file());
    let cfg = std::fs::read_to_string(tmp.path().join("cross_check/config.lua")).unwrap();
    assert!(cfg.contains("config.reacting = true"));
    assert!(tmp.path().join("cross_check/udf-inflow.lua").is_file());

    // Verify OpenFOAM detonationFoam oracle bundle generation on low-Mach annular channel
    let of_dir = tempfile::tempdir().unwrap();
    let of_spec = FluidProblemSpec {
        name: "openfoam_det".into(),
        geometry: GeometrySpec::FullVehicle {
            reference_length_m: 0.5,
            reference_area_m2: 0.1,
            angle_of_attack_deg: 0.0,
        },
        freestream: FreestreamState {
            speed_m_s: 50.0,
            ..combustor_freestream()
        },
        ..spec
    };
    let of_manifest = execute_or_bundle(&of_spec, of_dir.path(), false).unwrap();
    assert_eq!(of_manifest.routing.primary, SolverBackendId::OpenFoam);
    let ctrl = std::fs::read_to_string(of_dir.path().join("system/controlDict")).unwrap();
    assert!(ctrl.contains("detonationFoam"));
    assert!(of_dir.path().join("constant/dynamicMeshDict").is_file());
    assert!(of_dir.path().join("constant/chemistryProperties").is_file());
}
