use super::*;

mod scale_resolving;

fn sea_level_air(speed_m_s: f64) -> FreestreamState {
    FreestreamState {
        speed_m_s,
        density_kg_m3: 1.225,
        pressure_pa: 101_325.0,
        temperature_k: 288.15,
        viscosity_pa_s: 1.789e-5,
        conductivity_w_m_k: 0.0253,
        gas_constant_j_kg_k: 287.05,
        gamma: 1.4,
        mean_free_path_m: None,
        gas: GasCompositionKind::EarthAir,
    }
}

#[test]
fn routes_fruit_fly_flapping_fsi_to_openfoam_with_precice() {
    let tmp = tempfile::tempdir().unwrap();
    let spec = FluidProblemSpec {
        name: "fruit_fly_hover".into(),
        geometry: GeometrySpec::FlappingWing {
            chord_m: 1.0e-3,
            span_m: 3.0e-3,
            frequency_hz: 220.0,
            stroke_amplitude_deg: 140.0,
        },
        freestream: sea_level_air(1.5),
        wall: WallThermalBoundary::Adiabatic,
        physics: PhysicsFlags {
            fsi_coupled: true,
            unsteady: true,
            ..PhysicsFlags::default()
        },
        fidelity: FidelityTarget::Standard,
        detonation: None,
    };
    let manifest = execute_or_bundle(&spec, tmp.path(), false).unwrap();
    assert_eq!(
        manifest.regime.class,
        FlowRegimeClass::CreepingFlappingLowRe
    );
    assert!(manifest.regime.metrics.reynolds < 500.0);
    assert_eq!(manifest.routing.primary, SolverBackendId::OpenFoam);
    assert!(manifest.artifacts.iter().any(|a| a == "precice-config.xml"));
    assert!(tmp.path().join("system/controlDict").is_file());
    assert!(tmp.path().join("precice-config.xml").is_file());
}

#[test]
fn routes_c172_cruise_and_transonic_wing_with_overlap() {
    let tmp = tempfile::tempdir().unwrap();
    let c172 = FluidProblemSpec {
        name: "c172_cruise".into(),
        geometry: GeometrySpec::FullVehicle {
            reference_length_m: 1.5,
            reference_area_m2: 16.17,
            angle_of_attack_deg: 2.5,
        },
        freestream: sea_level_air(62.0),
        wall: WallThermalBoundary::Adiabatic,
        physics: PhysicsFlags::default(),
        fidelity: FidelityTarget::Verification,
        detonation: None,
    };
    let c172_manifest = execute_or_bundle(&c172, &tmp.path().join("c172"), false).unwrap();
    assert_eq!(
        c172_manifest.regime.class,
        FlowRegimeClass::IncompressibleSubsonic
    );
    assert!(
        c172_manifest
            .routing
            .overlap_backends
            .contains(&SolverBackendId::OpenFoam)
    );
    assert!(
        c172_manifest
            .routing
            .overlap_backends
            .contains(&SolverBackendId::Su2)
    );
    assert!(c172_manifest.routing.cross_check.is_some());

    let transonic = FluidProblemSpec {
        name: "transonic_wing".into(),
        geometry: GeometrySpec::WingSection {
            chord_m: 1.2,
            span_m: 10.0,
            angle_of_attack_deg: 1.8,
        },
        freestream: FreestreamState {
            speed_m_s: 245.0,
            density_kg_m3: 0.4135,
            pressure_pa: 26_436.0,
            temperature_k: 223.25,
            viscosity_pa_s: 1.458e-5,
            conductivity_w_m_k: 0.020,
            ..sea_level_air(245.0)
        },
        wall: WallThermalBoundary::Adiabatic,
        physics: PhysicsFlags::default(),
        fidelity: FidelityTarget::Standard,
        detonation: None,
    };
    let trans_manifest = execute_or_bundle(&transonic, &tmp.path().join("trans"), false).unwrap();
    assert_eq!(
        trans_manifest.regime.class,
        FlowRegimeClass::CompressibleTransonicSupersonic
    );
    assert_eq!(trans_manifest.routing.primary, SolverBackendId::Su2);
    assert_eq!(
        trans_manifest.routing.cross_check,
        Some(SolverBackendId::OpenFoam)
    );
    assert!(tmp.path().join("trans/su2_case.cfg").is_file());
    assert!(
        tmp.path()
            .join("trans/cross_check/system/controlDict")
            .is_file()
    );
}

#[test]
fn routes_hypersonic_reentry_and_executes_native_sphere_live() {
    let tmp = tempfile::tempdir().unwrap();
    let shuttle = FluidProblemSpec {
        name: "shuttle_entry".into(),
        geometry: GeometrySpec::FullVehicle {
            reference_length_m: 32.8,
            reference_area_m2: 249.9,
            angle_of_attack_deg: 40.0,
        },
        freestream: FreestreamState {
            speed_m_s: 5_400.0,
            density_kg_m3: 3.1e-4,
            pressure_pa: 20.0,
            temperature_k: 220.0,
            viscosity_pa_s: 1.44e-5,
            conductivity_w_m_k: 0.020,
            ..sea_level_air(5_400.0)
        },
        wall: WallThermalBoundary::RadiativeEquilibrium { emissivity: 0.85 },
        physics: PhysicsFlags {
            non_equilibrium_chemistry: true,
            ..PhysicsFlags::default()
        },
        fidelity: FidelityTarget::Verification,
        detonation: None,
    };
    let shuttle_m = execute_or_bundle(&shuttle, &tmp.path().join("shuttle"), false).unwrap();
    assert_eq!(
        shuttle_m.regime.class,
        FlowRegimeClass::HypersonicHighEnthalpyReentry
    );
    assert_eq!(shuttle_m.routing.primary, SolverBackendId::Su2);
    assert_eq!(
        shuttle_m.routing.cross_check,
        Some(SolverBackendId::Eilmer4)
    );
    let cfg = std::fs::read_to_string(tmp.path().join("shuttle/su2_case.cfg")).unwrap();
    assert!(cfg.contains("NEMO_NAVIER_STOKES"));
    assert!(cfg.contains("AIR-5"));

    let native_sphere = FluidProblemSpec {
        name: "sphere_live".into(),
        geometry: GeometrySpec::SphereForebody {
            radius_m: 0.01,
            outer_radius_m: 0.025,
            radial_cells: 16,
            angular_cells: 16,
            stretching: 2.5,
        },
        freestream: FreestreamState {
            speed_m_s: 1_041.656_8,
            density_kg_m3: 0.003_483_7,
            pressure_pa: 300.0,
            temperature_k: 300.0,
            viscosity_pa_s: 1.8e-5,
            conductivity_w_m_k: 0.025_116_875,
            ..sea_level_air(1_041.656_8)
        },
        wall: WallThermalBoundary::Isothermal {
            temperature_k: 300.0,
        },
        physics: PhysicsFlags::default(),
        fidelity: FidelityTarget::Standard,
        detonation: None,
    };
    let live_m = execute_or_bundle(&native_sphere, &tmp.path().join("sphere"), true).unwrap();
    assert_eq!(live_m.routing.primary, SolverBackendId::AceCfdNative);
    assert!(live_m.summary.executed_live);
    assert!(live_m.summary.stagnation_heat_flux_w_m2.is_some());
    assert!(tmp.path().join("sphere/sphere_live_field.vts").is_file());
    assert!(tmp.path().join("sphere/sphere_live_wall.vtp").is_file());
    assert!(tmp.path().join("sphere/run_manifest.json").is_file());
}

#[test]
fn routes_vleo_satellite_to_sparta_dsmc() {
    let tmp = tempfile::tempdir().unwrap();
    let vleo = FluidProblemSpec {
        name: "vleo_sat_200km".into(),
        geometry: GeometrySpec::FullVehicle {
            reference_length_m: 1.0,
            reference_area_m2: 0.4,
            angle_of_attack_deg: 0.0,
        },
        freestream: FreestreamState {
            speed_m_s: 7_784.0,
            density_kg_m3: 2.8e-10,
            pressure_pa: 8.6e-5,
            temperature_k: 854.0,
            viscosity_pa_s: 3.5e-5,
            conductivity_w_m_k: 0.06,
            gas_constant_j_kg_k: 377.0,
            gamma: 1.55,
            mean_free_path_m: Some(120.0),
            gas: GasCompositionKind::EarthVleo,
        },
        wall: WallThermalBoundary::Isothermal {
            temperature_k: 350.0,
        },
        physics: PhysicsFlags {
            rarefied_dsmc: true,
            ..PhysicsFlags::default()
        },
        fidelity: FidelityTarget::Standard,
        detonation: None,
    };
    let m = execute_or_bundle(&vleo, tmp.path(), false).unwrap();
    assert_eq!(m.regime.class, FlowRegimeClass::FreeMolecularVleo);
    assert_eq!(m.routing.primary, SolverBackendId::SpartaDsmc);
    assert!(tmp.path().join("in.sparta").is_file());
}

#[test]
fn every_registered_backend_passes_strict_fsf_free_software_audit() {
    let solvers = detect_available_solvers();
    assert_eq!(solvers.len(), 6);
    for solver in &solvers {
        assert!(solver.compliance.fsf_free, "{:?}", solver.id);
        assert!(
            solver.compliance.agpl3_compatible_via_gplv3,
            "{:?}",
            solver.id
        );
        assert!(
            solver
                .compliance
                .preferred_oci_runtimes
                .contains(&"podman".to_owned())
        );
    }
    let sparta = solvers
        .iter()
        .find(|s| s.id == SolverBackendId::SpartaDsmc)
        .unwrap();
    assert_eq!(sparta.license, SolverLicense::Gpl2OrLater);
    let su2 = solvers
        .iter()
        .find(|s| s.id == SolverBackendId::Su2)
        .unwrap();
    assert_eq!(su2.license, SolverLicense::Lgpl21OrLater);
    assert!(
        su2.compliance
            .forbidden_nonfree_components
            .iter()
            .any(|item| item.contains("ParMETIS"))
    );

    let tmp = tempfile::tempdir().unwrap();
    let wing = FluidProblemSpec {
        name: "transonic_audit".into(),
        geometry: GeometrySpec::WingSection {
            chord_m: 1.2,
            span_m: 10.0,
            angle_of_attack_deg: 1.5,
        },
        freestream: FreestreamState {
            speed_m_s: 250.0,
            density_kg_m3: 0.4135,
            pressure_pa: 26_436.0,
            temperature_k: 223.25,
            ..sea_level_air(250.0)
        },
        wall: WallThermalBoundary::Adiabatic,
        physics: PhysicsFlags::default(),
        fidelity: FidelityTarget::Standard,
        detonation: None,
    };
    let manifest = execute_or_bundle(&wing, tmp.path(), false).unwrap();
    assert_eq!(manifest.routing.primary, SolverBackendId::Su2);
    assert!(!manifest.routing.compliance_notes.is_empty());
    let cfg = std::fs::read_to_string(tmp.path().join("su2_case.cfg")).unwrap();
    assert!(cfg.contains("WITHOUT non-free ParMETIS"));
    let decomp =
        std::fs::read_to_string(tmp.path().join("cross_check/system/decomposeParDict")).unwrap();
    assert!(decomp.contains("method scotch;"));
}

#[test]
fn routes_and_executes_native_ugks_ugkwp_across_all_knudsen_regimes() {
    let cont_dir = tempfile::tempdir().unwrap();
    let cont_spec = FluidProblemSpec {
        name: "ugks_continuum_low_mach".into(),
        geometry: GeometrySpec::Channel1D {
            length_m: 1.0,
            cells: 32,
        },
        freestream: sea_level_air(10.0),
        wall: WallThermalBoundary::Isothermal {
            temperature_k: 288.15,
        },
        physics: PhysicsFlags::default(),
        fidelity: FidelityTarget::Standard,
        detonation: None,
    };
    let cont_manifest = execute_or_bundle(&cont_spec, cont_dir.path(), true).unwrap();
    assert_eq!(
        cont_manifest.regime.class,
        FlowRegimeClass::IncompressibleSubsonic
    );
    assert_eq!(
        cont_manifest.routing.primary,
        SolverBackendId::AceUgksNative
    );
    assert!(cont_manifest.summary.executed_live);
    assert!(cont_manifest.summary.converged);
    assert!(
        cont_dir
            .path()
            .join("ugks_continuum_low_mach_ugks_profile.vtp")
            .is_file()
    );
    assert!(cont_dir.path().join("run_manifest.json").is_file());

    for (name, mfp, expected_class) in [
        (
            "ugks_transitional_slip",
            1.0,
            FlowRegimeClass::TransitionalSlipRarefied,
        ),
        (
            "ugks_free_molecular_vleo",
            15.0,
            FlowRegimeClass::FreeMolecularVleo,
        ),
    ] {
        let rare_dir = tempfile::tempdir().unwrap();
        let rare_spec = FluidProblemSpec {
            name: name.into(),
            geometry: GeometrySpec::Channel1D {
                length_m: 1.0,
                cells: 32,
            },
            freestream: FreestreamState {
                speed_m_s: 300.0,
                density_kg_m3: 1.0e-5,
                pressure_pa: 0.8,
                temperature_k: 280.0,
                mean_free_path_m: Some(mfp),
                gas: GasCompositionKind::EarthVleo,
                ..sea_level_air(300.0)
            },
            wall: WallThermalBoundary::Isothermal {
                temperature_k: 350.0,
            },
            physics: PhysicsFlags::default(),
            fidelity: FidelityTarget::Standard,
            detonation: None,
        };
        let rare_manifest = execute_or_bundle(&rare_spec, rare_dir.path(), true).unwrap();
        assert_eq!(
            rare_manifest.routing.primary,
            SolverBackendId::AceUgksNative
        );
        assert_eq!(rare_manifest.regime.class, expected_class);
        assert!(rare_manifest.summary.executed_live);
        assert!(rare_manifest.summary.converged);
        assert!(
            rare_dir
                .path()
                .join(format!("{name}_ugks_profile.vtp"))
                .is_file()
        );
        assert!(rare_dir.path().join("run_manifest.json").is_file());
    }
}

#[test]
fn routes_and_executes_3d_octree_planetary_ugkwp_with_oracle_crosscheck() {
    let mars_dir = tempfile::tempdir().unwrap();
    let mars_spec = FluidProblemSpec {
        name: "mars_octree_entry".into(),
        geometry: GeometrySpec::OctreeBody3D {
            reference_length_m: 1.0,
            max_level: 2,
            two_temperature: true,
        },
        freestream: FreestreamState {
            speed_m_s: 2_500.0,
            density_kg_m3: 2.0e-3,
            pressure_pa: 120.0,
            temperature_k: 210.0,
            gas_constant_j_kg_k: 192.0,
            gamma: 1.29,
            gas: GasCompositionKind::MarsCo2,
            ..sea_level_air(2_500.0)
        },
        wall: WallThermalBoundary::RadiativeEquilibrium { emissivity: 0.85 },
        physics: PhysicsFlags {
            non_equilibrium_chemistry: true,
            ..PhysicsFlags::default()
        },
        fidelity: FidelityTarget::Verification,
        detonation: None,
    };
    let mars_manifest = execute_or_bundle(&mars_spec, mars_dir.path(), true).unwrap();
    assert_eq!(
        mars_manifest.routing.primary,
        SolverBackendId::AceUgksNative
    );
    assert!(mars_manifest.routing.cross_check.is_some());
    assert!(mars_manifest.summary.executed_live);
    assert!(
        mars_dir
            .path()
            .join("mars_octree_entry_ugkwp3d.vtu")
            .is_file()
    );
    assert!(mars_dir.path().join("run_manifest.json").is_file());

    let vleo_dir = tempfile::tempdir().unwrap();
    let vleo_spec = FluidProblemSpec {
        name: "vleo_octree_3d".into(),
        geometry: GeometrySpec::OctreeBody3D {
            reference_length_m: 1.0,
            max_level: 1,
            two_temperature: false,
        },
        freestream: FreestreamState {
            speed_m_s: 7_700.0,
            density_kg_m3: 2.0e-10,
            pressure_pa: 5.0e-5,
            temperature_k: 850.0,
            mean_free_path_m: Some(1.0),
            gas: GasCompositionKind::EarthVleo,
            ..sea_level_air(7_700.0)
        },
        wall: WallThermalBoundary::Isothermal {
            temperature_k: 350.0,
        },
        physics: PhysicsFlags {
            rarefied_dsmc: true,
            ..PhysicsFlags::default()
        },
        fidelity: FidelityTarget::Verification,
        detonation: None,
    };
    let vleo_manifest = execute_or_bundle(&vleo_spec, vleo_dir.path(), true).unwrap();
    assert_eq!(
        vleo_manifest.routing.primary,
        SolverBackendId::AceUgksNative
    );
    assert_eq!(
        vleo_manifest.routing.cross_check,
        Some(SolverBackendId::SpartaDsmc)
    );
    assert!(vleo_manifest.summary.executed_live);
    assert!(vleo_dir.path().join("vleo_octree_3d_ugkwp3d.vtu").is_file());
    assert!(vleo_dir.path().join("cross_check/in.sparta").is_file());
}
