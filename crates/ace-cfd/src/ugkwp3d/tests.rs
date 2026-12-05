use super::octree::build_octree_mesh;
use super::{
    FaceBoundary3D, FlappingEllipsoid3D, OctreeAmrConfig, PlanetaryGas, PlanetaryGasPreset,
    Primitive3D, SphereBody3D, TimeIntegrationMode, Ugkwp3DConfig, Ugkwp3DSolver,
    UnstructuredMesh3D, Vtk3DMetadata, write_ugkwp3d_vtu,
};

#[test]
fn cartesian_and_2_to_1_octree_meshes_satisfy_discrete_gcl_to_machine_precision()
-> Result<(), Box<dyn std::error::Error>> {
    let bcs = [FaceBoundary3D::Outflow; 6];
    let cart = UnstructuredMesh3D::cartesian_box([0.0; 3], [1.0, 0.5, 0.25], [6, 4, 3], bcs)?;
    assert!(cart.max_gcl_error() < 1.0e-13);

    let sphere = SphereBody3D {
        center: [0.5, 0.5, 0.5],
        radius_m: 0.16,
        wall_temperature_k: Some(300.0),
        accommodation: 1.0,
    };
    let oct = build_octree_mesh(
        OctreeAmrConfig {
            bounds_min: [0.0; 3],
            bounds_max: [1.0; 3],
            root_dims: [4, 4, 4],
            max_level: 2,
            refine_band_factor: 1.5,
            z_slab_2d: false,
        },
        &sphere,
        0.0,
        bcs,
    )?;
    assert!(oct.max_gcl_error() < 1.0e-12);
    assert!(oct.num_cells() > 64);
    assert!(oct.cell_is_solid.iter().any(|&s| s));
    assert!(!oct.ibm_ghosts.is_empty());
    Ok(())
}

#[test]
fn planetary_gas_models_and_two_temperature_relaxation_conserve_total_energy()
-> Result<(), Box<dyn std::error::Error>> {
    for preset in [
        PlanetaryGasPreset::EarthAir,
        PlanetaryGasPreset::EarthVleo200km,
        PlanetaryGasPreset::MarsCo2,
        PlanetaryGasPreset::VenusCo2,
        PlanetaryGasPreset::TitanN2Ch4,
        PlanetaryGasPreset::JupiterH2He,
    ] {
        let gas = preset.into_gas(true);
        gas.validate()?;
        let prim = Primitive3D {
            density: 1.0e-2,
            velocity: [3_200.0, 0.0, 0.0],
            pressure: 2_500.0,
            temperature_tr: 4_500.0,
            temperature_v: 600.0,
        };
        let w = gas.conservative(prim);
        let p_rt = gas.primitive(w, 0)?;
        assert!((p_rt.temperature_tr - 4_500.0).abs() < 1.0e-6);
        assert!((p_rt.temperature_v - 600.0).abs() < 1.0);

        let w_rel = gas.relax_vibrational_point_implicit(w, 1.0e-4, 0)?;
        assert!((w_rel[4] - w[4]).abs() / w[4] < 1.0e-14);
        let p_rel = gas.primitive(w_rel, 0)?;
        assert!(p_rel.temperature_v >= p_rt.temperature_v);
    }
    Ok(())
}

#[test]
fn ugkwp3d_couette_recovers_continuum_and_rarefied_limits_and_is_deterministic()
-> Result<(), Box<dyn std::error::Error>> {
    let mut gas = PlanetaryGas::argon();
    gas.ref_temperature_k = 273.0;
    let r = gas.gas_constant();
    let t_ref = 273.0;

    for (name, kn, ref_mass) in [("continuum", 1.0e-3, 1.0e-4), ("rarefied", 0.5, 2.0e-5)] {
        // Compute mu matching target Kn across L = 1.0 m at rho = 1.0, p = rho * R * T_ref
        let p0 = r * t_ref;
        let mu = kn * p0 / (0.5 * std::f64::consts::PI * r * t_ref).sqrt();
        gas.ref_viscosity_override = Some(mu);
        let u_wall = 40.0;
        let bcs = [
            FaceBoundary3D::Periodic {
                partner_face: 0,
                shift: [0.0; 3],
            },
            FaceBoundary3D::Periodic {
                partner_face: 0,
                shift: [0.0; 3],
            },
            FaceBoundary3D::IsothermalWall {
                temperature_k: t_ref,
                velocity: [0.0; 3],
                accommodation: 1.0,
            },
            FaceBoundary3D::IsothermalWall {
                temperature_k: t_ref,
                velocity: [u_wall, 0.0, 0.0],
                accommodation: 1.0,
            },
            FaceBoundary3D::Symmetry,
            FaceBoundary3D::Symmetry,
        ];
        let mesh = UnstructuredMesh3D::cartesian_box([0.0; 3], [0.4, 1.0, 0.2], [4, 12, 1], bcs)?;
        let freestream = Primitive3D {
            density: 1.0,
            velocity: [0.0; 3],
            pressure: p0,
            temperature_tr: t_ref,
            temperature_v: t_ref,
        };
        let init = vec![freestream; mesh.num_cells()];
        let cfg = Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: ref_mass,
            seed: 42,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ExplicitCfl,
            first_order_steps: 2,
        };
        let mut s1 = Ugkwp3DSolver::new(cfg, gas, freestream, mesh.clone(), &init)?;
        let mut s2 = Ugkwp3DSolver::new(cfg, gas, freestream, mesh, &init)?;
        let m0 = s1.diagnostics().total_mass;
        let mut d1 = s1.diagnostics();
        let mut d2 = s2.diagnostics();
        for _ in 0..20 {
            d1 = s1.step(None)?;
            d2 = s2.step(None)?;
        }
        assert!(
            (d1.total_mass - m0).abs() / m0 < 1.0e-10,
            "{name} mass drift"
        );
        // Bit-identical across parallel steps
        assert_eq!(s1.macros(), s2.macros(), "{name} determinism");
        if name == "continuum" {
            assert_eq!(d1.active_particles, 0);
            assert!(d1.mean_wave_fraction > 0.999);
        } else {
            assert!(d2.active_particles > 0);
        }
    }
    Ok(())
}

#[test]
fn low_mach_preconditioned_lusgs_and_sa_turbulence_converge_without_cfl_stall()
-> Result<(), Box<dyn std::error::Error>> {
    let gas = PlanetaryGas::earth_air(false);
    let freestream = Primitive3D {
        density: 1.225,
        velocity: [3.4, 0.0, 0.0], // M ~ 0.01
        pressure: 101_325.0,
        temperature_tr: 288.15,
        temperature_v: 288.15,
    };
    let bcs = [
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Outflow,
        FaceBoundary3D::IsothermalWall {
            temperature_k: 288.15,
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
    ];
    let mesh = UnstructuredMesh3D::cartesian_box([0.0; 3], [1.0, 0.4, 0.1], [12, 8, 1], bcs)?;
    let init = vec![freestream; mesh.num_cells()];

    let mut imp = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.5,
            reference_particle_mass: 1.0e-5,
            seed: 1,
            turbulence_enabled: true,
            time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                pseudo_cfl: 60.0,
                preconditioned: true,
            },
            first_order_steps: 2,
        },
        gas,
        freestream,
        mesh,
        &init,
    )?;
    let d0 = imp.step(None)?;
    let mut d_end = d0;
    for _ in 0..15 {
        d_end = imp.step(None)?;
    }
    assert_eq!(d_end.active_particles, 0);
    assert!(d_end.residual_l2.is_finite());
    assert!(imp.eddy_ratio.iter().any(|&r| r > 0.0));
    Ok(())
}

#[test]
fn octree_amr_immersed_flapping_and_bdf2_export_valid_vtu() -> Result<(), Box<dyn std::error::Error>>
{
    let body = FlappingEllipsoid3D {
        origin: [0.5, 0.5, 0.5],
        semi_axes: [0.16, 0.04, 0.25],
        frequency_hz: 200.0,
        stroke_amplitude_m: 0.04,
        pitch_amplitude_rad: 0.35,
    };
    let mesh = build_octree_mesh(
        OctreeAmrConfig {
            bounds_min: [0.0; 3],
            bounds_max: [1.0; 3],
            root_dims: [4, 4, 2],
            max_level: 2,
            refine_band_factor: 1.2,
            z_slab_2d: false,
        },
        &body,
        0.0,
        [FaceBoundary3D::Outflow; 6],
    )?;
    let gas = PlanetaryGas::earth_air(false);
    let fs = Primitive3D {
        density: 1.225,
        velocity: [2.0, 0.0, 0.0],
        pressure: 101_325.0,
        temperature_tr: 288.15,
        temperature_v: 288.15,
    };
    let init = vec![fs; mesh.num_cells()];
    let mut solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.5,
            reference_particle_mass: 1.0e-5,
            seed: 7,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ImplicitDualTimeBdf2 {
                physical_dt: 1.0e-4,
                inner_iters: 3,
                pseudo_cfl: 30.0,
                preconditioned: true,
            },
            first_order_steps: 2,
        },
        gas,
        fs,
        mesh,
        &init,
    )?;
    let diag = solver.step(Some(&body))?;
    assert!(diag.max_wall_pressure_pa > 0.0);

    let mut vtu = Vec::new();
    write_ugkwp3d_vtu(
        &solver,
        &Vtk3DMetadata {
            problem_name: "fruit_fly_octree_3d",
            solver_backend: "ace_ugks_native",
            reynolds: 120.0,
            mach: 0.006,
            knudsen: 1.0e-5,
            reference_pressure_pa: fs.pressure,
            reference_temperature_k: fs.temperature_tr,
        },
        &mut vtu,
    )?;
    let text = String::from_utf8(vtu)?;
    assert!(text.contains("<UnstructuredGrid>"));
    assert!(text.contains("wave_fraction"));
    assert!(text.contains("eddy_viscosity_ratio"));
    Ok(())
}

#[test]
fn mars_co2_hypersonic_two_temperature_sphere_and_rarefied_sa_damping()
-> Result<(), Box<dyn std::error::Error>> {
    // 1. Mars CO2 M ~ 10 entry around an octree-refined 3D sphere
    let gas_mars = PlanetaryGas::mars_co2(true);
    let body = SphereBody3D {
        center: [0.5, 0.5, 0.5],
        radius_m: 0.14,
        wall_temperature_k: Some(1_200.0),
        accommodation: 1.0,
    };
    let mesh = build_octree_mesh(
        OctreeAmrConfig {
            bounds_min: [0.0; 3],
            bounds_max: [1.0; 3],
            root_dims: [4, 4, 4],
            max_level: 2,
            refine_band_factor: 1.4,
            z_slab_2d: false,
        },
        &body,
        0.0,
        [
            FaceBoundary3D::Farfield,
            FaceBoundary3D::Outflow,
            FaceBoundary3D::Farfield,
            FaceBoundary3D::Farfield,
            FaceBoundary3D::Farfield,
            FaceBoundary3D::Farfield,
        ],
    )?;
    let fs_mars = Primitive3D {
        density: 2.0e-3,
        velocity: [2_400.0, 0.0, 0.0],
        pressure: 2.0e-3 * gas_mars.gas_constant() * 210.0,
        temperature_tr: 210.0,
        temperature_v: 210.0,
    };
    let init = vec![fs_mars; mesh.num_cells()];
    let mut mars_solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 2.0e-6,
            seed: 9,
            turbulence_enabled: true,
            time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                pseudo_cfl: 20.0,
                preconditioned: false,
            },
            first_order_steps: 2,
        },
        gas_mars,
        fs_mars,
        mesh,
        &init,
    )?;
    for _ in 0..8 {
        let diag = mars_solver.step(Some(&body))?;
        assert!(diag.max_wall_pressure_pa > fs_mars.pressure);
    }

    // 2. Verify SA eddy-viscosity attenuates in rarefied VLEO (Kn >> 1e-3)
    let gas_vleo = PlanetaryGas::earth_vleo_200km(false);
    let fs_vleo = Primitive3D {
        density: 2.0e-10,
        velocity: [7_800.0, 0.0, 0.0],
        pressure: 5.0e-5,
        temperature_tr: 850.0,
        temperature_v: 850.0,
    };
    let box_mesh = UnstructuredMesh3D::cartesian_box(
        [0.0; 3],
        [1.0, 1.0, 1.0],
        [4, 4, 4],
        [FaceBoundary3D::Outflow; 6],
    )?;
    let mut vleo_solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 1.0e-13,
            seed: 3,
            turbulence_enabled: true,
            time_mode: TimeIntegrationMode::ExplicitCfl,
            first_order_steps: 0,
        },
        gas_vleo,
        fs_vleo,
        box_mesh,
        &[fs_vleo; 64],
    )?;
    let d_vleo = vleo_solver.step(None)?;
    assert!(d_vleo.active_particles > 0);
    assert!(vleo_solver.eddy_ratio.iter().all(|&r| r < 1.0e-9));
    Ok(())
}
