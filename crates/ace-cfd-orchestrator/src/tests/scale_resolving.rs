use super::*;

#[test]
fn unsteady_high_re_emits_scale_resolving_ddes_wmles_and_runs_native_amr() {
    let dir = tempfile::tempdir().unwrap();
    let octree_spec = FluidProblemSpec {
        name: "hlpw_unsteady_octree".into(),
        geometry: GeometrySpec::OctreeBody3D {
            reference_length_m: 1.0,
            max_level: 2,
            two_temperature: false,
        },
        freestream: sea_level_air(65.0),
        wall: WallThermalBoundary::Adiabatic,
        physics: PhysicsFlags {
            unsteady: true,
            ..PhysicsFlags::default()
        },
        fidelity: FidelityTarget::Verification,
        detonation: None,
    };
    let manifest = execute_or_bundle(&octree_spec, &dir.path().join("native"), true).unwrap();
    assert!(manifest.summary.executed_live);
    assert!(
        dir.path()
            .join("native/hlpw_unsteady_octree_ugkwp3d.vtu")
            .is_file()
    );

    let wing_spec = FluidProblemSpec {
        name: "hlpw_unsteady_wing".into(),
        geometry: GeometrySpec::WingSection {
            chord_m: 1.2,
            span_m: 8.0,
            angle_of_attack_deg: 16.0,
        },
        ..octree_spec
    };
    let wing_dir = dir.path().join("wing");
    let wing_manifest = execute_or_bundle(&wing_spec, &wing_dir, false).unwrap();
    assert_eq!(wing_manifest.routing.primary, SolverBackendId::OpenFoam);
    let turb = std::fs::read_to_string(wing_dir.join("constant/turbulenceProperties")).unwrap();
    assert!(turb.contains("kOmegaSSTIDDES"));
    let su2_cfg = wing_dir.join("cross_check/su2_case.cfg");
    if su2_cfg.is_file() {
        let cfg = std::fs::read_to_string(su2_cfg).unwrap();
        assert!(cfg.contains("HYBRID_RANSLES= SA_DDES"));
    }
}
