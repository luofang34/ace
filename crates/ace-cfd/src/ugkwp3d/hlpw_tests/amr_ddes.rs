use super::super::octree::build_octree_mesh_unbounded;
use super::super::turbulence::TurbulenceModel3D;
use super::super::turbulence::ddes_length_scale;
use super::super::{
    CylinderZBody3D, FaceBoundary3D, NacaAirfoilSlab3D, OctreeAmrConfig, Primitive3D,
    SolutionAmrConfig, TimeIntegrationMode, Ugkwp3DConfig, Ugkwp3DSolver, Vtk3DMetadata,
    build_octree_mesh, write_ugkwp3d_vtu,
};
use super::{air_sea_level, assert_two_to_one_face_balance, totals};

#[test]
fn ddes_shields_attached_boundary_layer_and_switches_to_les_in_detached_wake()
-> Result<(), Box<dyn std::error::Error>> {
    // 1. Exact Spalart (2006) shielding function unit check:
    // Log-layer scaling nu_t ~ kappa^2 d^2 ||grad_u|| => r_d ~ 1.0 => f_d ~ 0.0 (shielded RANS)
    let (_, fd_attached) = ddes_length_scale(0.01, 0.004, 1.5e-5, 1.7e-2, 1.0e3, 0.99, 0.01, 0.65);
    let (d_les, fd_wake) = ddes_length_scale(0.50, 0.05, 1.5e-5, 5.0e-4, 5.0e2, 0.99, 0.01, 0.65);
    assert!(fd_attached < 1.0e-3, "attached fd={fd_attached}");
    assert!(fd_wake > 0.90, "wake fd={fd_wake}");
    assert!(d_les < 0.08, "wake length scale d_tilde={d_les}");

    // 2. Detached flow past CylinderZBody3D: SA-DDES lowers far-wake eddy viscosity vs SA-RANS
    let (gas, prim) = air_sea_level(75.0);
    let cyl = CylinderZBody3D {
        center_xy: [0.4, 0.5],
        radius_m: 0.1,
        wall_temperature_k: 288.15,
        accommodation: 1.0,
    };
    let bcs = [
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Outflow,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
    ];
    let mesh = build_octree_mesh(
        OctreeAmrConfig {
            bounds_min: [0.0, 0.0, 0.0],
            bounds_max: [1.6, 1.0, 0.2],
            root_dims: [8, 5, 1],
            max_level: 2,
            refine_band_factor: 1.4,
            z_slab_2d: true,
        },
        &cyl,
        0.0,
        bcs,
    )?;
    let init = vec![prim; mesh.num_cells()];
    let make_solver =
        |model: TurbulenceModel3D| -> Result<Ugkwp3DSolver, Box<dyn std::error::Error>> {
            Ok(Ugkwp3DSolver::new(
                Ugkwp3DConfig {
                    cfl: 0.4,
                    reference_particle_mass: 0.0,
                    seed: 9,
                    turbulence_enabled: true,
                    time_mode: TimeIntegrationMode::ImplicitDualTimeBdf2 {
                        physical_dt: 2.0e-4,
                        inner_iters: 2,
                        pseudo_cfl: 15.0,
                        preconditioned: true,
                    },
                    first_order_steps: 2,
                },
                gas,
                prim,
                mesh.clone(),
                &init,
            )?
            .with_turbulence_model(model))
        };

    let mut rans = make_solver(TurbulenceModel3D::SpalartAllmarasRans)?;
    let mut ddes = make_solver(TurbulenceModel3D::default_ddes())?;
    for _ in 0..8 {
        let dr = rans.step(Some(&cyl))?;
        let dd = ddes.step(Some(&cyl))?;
        assert!(dr.residual_l2.is_finite() && dd.residual_l2.is_finite());
    }
    let wake_cells: Vec<usize> = (0..ddes.mesh().num_cells())
        .filter(|&c| {
            !ddes.mesh().cell_is_solid[c]
                && ddes.mesh().cell_centers[c][0] > 0.65
                && (ddes.mesh().cell_centers[c][1] - 0.5).abs() < 0.25
        })
        .collect();
    assert!(!wake_cells.is_empty());
    let mean_fd_wake: f64 = wake_cells
        .iter()
        .map(|&c| ddes.ddes_shielding()[c])
        .sum::<f64>()
        / wake_cells.len() as f64;
    let mean_ratio_rans: f64 = wake_cells
        .iter()
        .map(|&c| rans.eddy_viscosity_ratio()[c])
        .sum::<f64>()
        / wake_cells.len() as f64;
    let mean_ratio_ddes: f64 = wake_cells
        .iter()
        .map(|&c| ddes.eddy_viscosity_ratio()[c])
        .sum::<f64>()
        / wake_cells.len() as f64;
    println!(
        "[DDES cylinder] fd_attached={fd_attached:.2e} fd_wake={fd_wake:.4} mean_fd_wake={mean_fd_wake:.4} ddes_ratio={mean_ratio_ddes:.3} rans_ratio={mean_ratio_rans:.3}"
    );
    assert!(
        mean_fd_wake > 0.3 && mean_ratio_ddes <= mean_ratio_rans,
        "DDES wake switching check: fd={mean_fd_wake:.3}, ddes_ratio={mean_ratio_ddes:.3}, rans_ratio={mean_ratio_rans:.3}"
    );
    Ok(())
}

#[test]
fn solution_adaptive_octree_amr_conserves_mass_momentum_energy_across_refine_and_coarsen()
-> Result<(), Box<dyn std::error::Error>> {
    let (gas, prim_fs) = air_sea_level(35.0);
    let bcs = [
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Outflow,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
    ];
    let mesh0 = build_octree_mesh_unbounded(
        OctreeAmrConfig {
            bounds_min: [0.0; 3],
            bounds_max: [2.0, 2.0, 0.25],
            root_dims: [8, 8, 1],
            max_level: 3,
            refine_band_factor: 1.2,
            z_slab_2d: true,
        },
        bcs,
    )?;
    let init_pulse: Vec<Primitive3D> = mesh0
        .cell_centers
        .iter()
        .map(|&[x, y, _]| {
            let r2 = (x - 1.0).powi(2) + (y - 1.0).powi(2);
            let e = (-r2 / 0.04).exp();
            Primitive3D {
                density: prim_fs.density * (1.0 + 0.15 * e),
                velocity: [
                    prim_fs.velocity[0] - 25.0 * (y - 1.0) * e,
                    25.0 * (x - 1.0) * e,
                    0.0,
                ],
                pressure: prim_fs.pressure * (1.0 - 0.08 * e),
                temperature_tr: prim_fs.temperature_tr,
                temperature_v: prim_fs.temperature_v,
            }
        })
        .collect();

    let mut solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 0.0,
            seed: 5,
            turbulence_enabled: true,
            time_mode: TimeIntegrationMode::ExplicitCfl,
            first_order_steps: 0,
        },
        gas,
        prim_fs,
        mesh0,
        &init_pulse,
    )?
    .with_turbulence_model(TurbulenceModel3D::default_ddes());

    let before_tot = totals(solver.mesh(), solver.macros());
    let criteria = SolutionAmrConfig {
        min_level: 0,
        max_level: 3,
        refine_threshold: 0.04,
        coarsen_threshold: 0.005,
        max_cells: 2_000,
        ..SolutionAmrConfig::default()
    };
    let rep_refine = solver.adapt_octree(&criteria, None)?;
    assert!(rep_refine.cells_refined > 0);
    assert!(rep_refine.cells_after > rep_refine.cells_before);
    assert_two_to_one_face_balance(solver.mesh());
    assert!(solver.mesh().max_gcl_error() < 1.0e-12);
    let after_refine_tot = totals(solver.mesh(), solver.macros());
    let mut max_rel_err = 0.0_f64;
    for (m, (&b, &a)) in before_tot.iter().zip(&after_refine_tot).enumerate().take(5) {
        if b.abs() > 1.0e-12 {
            let err = (a - b).abs() / b.abs();
            max_rel_err = max_rel_err.max(err);
            assert!(
                err < 1.0e-12,
                "refine conservation failed on component {m}: {b} vs {a}"
            );
        }
    }

    let mut coarsen_solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 0.0,
            seed: 5,
            turbulence_enabled: true,
            time_mode: TimeIntegrationMode::ExplicitCfl,
            first_order_steps: 0,
        },
        gas,
        prim_fs,
        solver.mesh().clone(),
        &vec![prim_fs; solver.mesh().num_cells()],
    )?;
    let rep_coarsen = coarsen_solver.adapt_octree(&criteria, None)?;
    assert!(rep_coarsen.cells_coarsened > 0);
    assert!(rep_coarsen.cells_after < rep_coarsen.cells_before);
    assert_two_to_one_face_balance(coarsen_solver.mesh());
    let mass_err =
        (rep_coarsen.mass_after_kg - rep_coarsen.mass_before_kg).abs() / rep_coarsen.mass_before_kg;
    assert!(mass_err < 1.0e-12, "coarsen mass error {mass_err}");
    println!(
        "[AMR conservation] refine {}->{} (+{} splits), max_cons_rel_err={:.2e}; coarsen {}->{} (-{} families), mass_rel_err={:.2e}",
        rep_refine.cells_before,
        rep_refine.cells_after,
        rep_refine.cells_refined,
        max_rel_err,
        rep_coarsen.cells_before,
        rep_coarsen.cells_after,
        rep_coarsen.cells_coarsened,
        mass_err,
    );
    Ok(())
}

#[test]
fn high_aoa_naca_airfoil_ddes_and_wmles_with_dynamic_solution_amr()
-> Result<(), Box<dyn std::error::Error>> {
    let (gas, prim) = air_sea_level(65.0);
    let airfoil = NacaAirfoilSlab3D {
        leading_edge_xy: [0.5, 0.75],
        chord_m: 0.45,
        thickness_ratio: 0.12,
        max_camber: 0.02,
        camber_pos: 0.4,
        aoa_rad: 16.0_f64.to_radians(),
    };
    let bcs = [
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Outflow,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
    ];
    let amr_cfg = OctreeAmrConfig {
        bounds_min: [0.0; 3],
        bounds_max: [2.2, 1.5, 0.2],
        root_dims: [11, 8, 1],
        max_level: 2,
        refine_band_factor: 1.4,
        z_slab_2d: true,
    };

    for (label, model) in [
        ("ddes", TurbulenceModel3D::default_ddes()),
        ("wmles", TurbulenceModel3D::default_wmles()),
    ] {
        let mesh = build_octree_mesh(amr_cfg, &airfoil, 0.0, bcs)?;
        let init = vec![prim; mesh.num_cells()];
        let mut solver = Ugkwp3DSolver::new(
            Ugkwp3DConfig {
                cfl: 0.4,
                reference_particle_mass: 0.0,
                seed: 21,
                turbulence_enabled: true,
                time_mode: TimeIntegrationMode::ImplicitDualTimeBdf2 {
                    physical_dt: 2.5e-4,
                    inner_iters: 2,
                    pseudo_cfl: 12.0,
                    preconditioned: true,
                },
                first_order_steps: 2,
            },
            gas,
            prim,
            mesh,
            &init,
        )?
        .with_turbulence_model(model);

        for _ in 0..8 {
            let d = solver.step(Some(&airfoil))?;
            assert!(d.residual_l2.is_finite(), "{label} blew up pre-AMR");
        }
        let report = solver.adapt_octree(
            &SolutionAmrConfig {
                min_level: 0,
                max_level: 3,
                refine_threshold: 0.015,
                coarsen_threshold: 0.002,
                max_cells: 6_000,
                protect_body_band: true,
                ..SolutionAmrConfig::default()
            },
            Some(&airfoil),
        )?;
        assert!(
            report.cells_refined > 0 && report.cells_after > report.cells_before,
            "{label} did not refine wake/shear layer (max_ind={:.4})",
            report.max_indicator
        );
        assert_two_to_one_face_balance(solver.mesh());
        assert!(solver.mesh().max_gcl_error() < 1.0e-12);

        let mut last_diag = solver.diagnostics();
        for _ in 0..4 {
            last_diag = solver.step(Some(&airfoil))?;
            assert!(
                last_diag.residual_l2.is_finite(),
                "{label} blew up post-AMR"
            );
        }
        println!(
            "[NACA 2412 16deg {label}] cells {}->{} (+{} refined), max_ind={:.4}, Fx={:.3} N, Fy={:.3} N, gcl={:.2e}",
            report.cells_before,
            report.cells_after,
            report.cells_refined,
            report.max_indicator,
            last_diag.force_n[0],
            last_diag.force_n[1],
            solver.mesh().max_gcl_error(),
        );
        assert!(
            last_diag.force_n[1] > 0.0,
            "{label} lift={}",
            last_diag.force_n[1]
        );
        assert!(
            last_diag.force_n[0] > 0.0,
            "{label} drag={}",
            last_diag.force_n[0]
        );

        let mut vtu_buf = Vec::new();
        write_ugkwp3d_vtu(
            &solver,
            &Vtk3DMetadata {
                problem_name: label,
                solver_backend: "ace_ugks_native",
                reynolds: 2.0e6,
                mach: 0.19,
                knudsen: 1.0e-7,
                reference_pressure_pa: prim.pressure,
                reference_temperature_k: prim.temperature_tr,
            },
            &mut vtu_buf,
        )?;
        assert!(!vtu_buf.is_empty());
    }
    Ok(())
}
