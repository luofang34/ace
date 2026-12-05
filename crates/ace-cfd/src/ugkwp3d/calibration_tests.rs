use super::octree::build_octree_mesh;
use super::{
    FaceBoundary3D, OctreeAmrConfig, PlanetaryGas, Primitive3D, SphereBody3D, TimeIntegrationMode,
    Ugkwp3DConfig, Ugkwp3DSolver, UnstructuredMesh3D,
};

fn periodic_x_symmetry_z(bottom: FaceBoundary3D, top: FaceBoundary3D) -> [FaceBoundary3D; 6] {
    [
        FaceBoundary3D::Periodic {
            partner_face: 0,
            shift: [0.0; 3],
        },
        FaceBoundary3D::Periodic {
            partner_face: 0,
            shift: [0.0; 3],
        },
        bottom,
        top,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
    ]
}

fn channel_area_xz(min: [f64; 3], max: [f64; 3]) -> f64 {
    (max[0] - min[0]) * (max[2] - min[2])
}

#[test]
fn fourier_heat_conduction_matches_analytic_prandtl_for_argon_and_air()
-> Result<(), Box<dyn std::error::Error>> {
    let t_cold = 300.0;
    let t_hot = 360.0;
    let t_mean = 0.5 * (t_cold + t_hot);
    let height = 1.0;
    let kn = 2.5e-3;
    let max = [0.2, height, 0.2];
    let area_wall = channel_area_xz([0.0; 3], max);

    for (name, mut gas, steps) in [
        ("argon", PlanetaryGas::argon(), 450usize),
        ("earth_air", PlanetaryGas::earth_air(false), 450usize),
    ] {
        let r = gas.gas_constant();
        let rho = 1.0;
        let p0 = rho * r * t_mean;
        let mu = kn * height * p0 / (0.5 * std::f64::consts::PI * r * t_mean).sqrt();
        gas.ref_viscosity_override = Some(mu);
        gas.ref_temperature_k = t_mean;

        let bcs = periodic_x_symmetry_z(
            FaceBoundary3D::IsothermalWall {
                temperature_k: t_cold,
                velocity: [0.0; 3],
                accommodation: 1.0,
            },
            FaceBoundary3D::IsothermalWall {
                temperature_k: t_hot,
                velocity: [0.0; 3],
                accommodation: 1.0,
            },
        );
        let mesh = UnstructuredMesh3D::stretched_channel([0.0; 3], max, [2, 12, 1], 1.2, bcs)?;
        let init_prim = Primitive3D {
            density: rho,
            velocity: [0.0; 3],
            pressure: p0,
            temperature_tr: t_mean,
            temperature_v: t_mean,
        };
        let init = vec![init_prim; mesh.num_cells()];
        let mut solver = Ugkwp3DSolver::new(
            Ugkwp3DConfig {
                cfl: 0.5,
                reference_particle_mass: 0.0,
                seed: 7,
                turbulence_enabled: false,
                time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                    pseudo_cfl: 250.0,
                    preconditioned: false,
                },
                first_order_steps: 2,
            },
            gas,
            init_prim,
            mesh,
            &init,
        )?;
        let mut diag = solver.diagnostics();
        for _ in 0..steps {
            diag = solver.step(None)?;
        }
        let gamma = gas.gamma_tr(t_mean);
        let cp = gamma * r / (gamma - 1.0);
        let pr = gas.prandtl(t_mean);
        let kappa = mu * cp / pr;
        let q_exact = kappa * (t_hot - t_cold) / height;
        let q_num = diag.peak_wall_heat_flux_w_m2;
        let rel_err = (q_num - q_exact).abs() / q_exact;
        assert!(
            rel_err < 0.04,
            "{name} Fourier heat flux error {rel_err:.4} >= 4% (q_num={q_num:.4}, q_exact={q_exact:.4})"
        );
        assert!(
            diag.integrated_heating_w.abs() < 0.05 * q_exact * area_wall,
            "{name} net top+bottom wall heat balance mismatch: {}",
            diag.integrated_heating_w
        );
    }
    Ok(())
}

#[test]
fn couette_wall_shear_and_rarefied_slip_match_theory() -> Result<(), Box<dyn std::error::Error>> {
    let mut gas = PlanetaryGas::argon();
    let t_ref = 273.15;
    let r = gas.gas_constant();
    let p0 = r * t_ref;
    let height = 1.0;
    let u_wall = 35.0;
    let max = [0.2, height, 0.2];
    let area_wall = channel_area_xz([0.0; 3], max);

    // 1. Continuum Couette wall shear vs exact analytic tau_w = mu * U / H
    let kn_cont = 2.5e-3;
    let mu_cont = kn_cont * height * p0 / (0.5 * std::f64::consts::PI * r * t_ref).sqrt();
    gas.ref_viscosity_override = Some(mu_cont);
    gas.ref_temperature_k = t_ref;

    let bcs = periodic_x_symmetry_z(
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
    );
    let mesh = UnstructuredMesh3D::stretched_channel([0.0; 3], max, [2, 12, 1], 1.2, bcs)?;
    let init_prim = Primitive3D {
        density: 1.0,
        velocity: [0.5 * u_wall, 0.0, 0.0],
        pressure: p0,
        temperature_tr: t_ref,
        temperature_v: t_ref,
    };
    let init = vec![init_prim; mesh.num_cells()];
    let mut solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.5,
            reference_particle_mass: 0.0,
            seed: 11,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                pseudo_cfl: 150.0,
                preconditioned: false,
            },
            first_order_steps: 2,
        },
        gas,
        init_prim,
        mesh,
        &init,
    )?;
    for _ in 0..1200 {
        solver.step(None)?;
    }
    let mut bottom_cell = 0;
    let mut min_y = f64::INFINITY;
    for (c, center) in solver.mesh().cell_centers.iter().enumerate() {
        if center[1] < min_y {
            min_y = center[1];
            bottom_cell = c;
        }
    }
    let p_bot = gas.primitive(solver.macros()[bottom_cell], bottom_cell)?;
    let tau_bottom = mu_cont * p_bot.velocity[0] / (min_y + gas.mean_free_path(p_bot));
    let tau_exact = mu_cont * u_wall / height;
    let shear_err = (tau_bottom - tau_exact).abs() / tau_exact;
    assert!(
        shear_err < 0.04,
        "continuum Couette shear error {shear_err:.4} >= 4% (tau={tau_bottom:.4}, exact={tau_exact:.4}, area={area_wall:.3})"
    );

    // 2. Rarefied Kn = 0.5 Couette with kinetic UGKWP particles shows Maxwell slip & mass conservation
    let kn_rare = 0.5;
    let mu_rare = kn_rare * height * p0 / (0.5 * std::f64::consts::PI * r * t_ref).sqrt();
    gas.ref_viscosity_override = Some(mu_rare);
    let mesh_r = UnstructuredMesh3D::cartesian_box([0.0; 3], max, [2, 10, 1], bcs)?;
    let init_r = vec![init_prim; mesh_r.num_cells()];
    let mut solver_r = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.45,
            reference_particle_mass: 5.0e-6,
            seed: 19,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ExplicitCfl,
            first_order_steps: 2,
        },
        gas,
        init_prim,
        mesh_r,
        &init_r,
    )?;
    let m0 = solver_r.diagnostics().total_mass;
    let mut d_r = solver_r.diagnostics();
    let mut u_low_sum = 0.0_f64;
    let mut avg_cnt = 0usize;
    for step_idx in 0..100 {
        d_r = solver_r.step(None)?;
        if step_idx >= 40 {
            let p0 = gas.primitive(solver_r.macros()[0], 0)?;
            let p1 = gas.primitive(solver_r.macros()[1], 1)?;
            u_low_sum += 0.5 * (p0.velocity[0] + p1.velocity[0]);
            avg_cnt = avg_cnt.wrapping_add(1);
        }
    }
    assert!((d_r.total_mass - m0).abs() / m0 < 1.0e-10);
    assert!(d_r.active_particles > 0);
    let u_low_avg = u_low_sum / avg_cnt.max(1) as f64;
    assert!(
        u_low_avg > 0.05 * u_wall && u_low_avg < 0.5 * u_wall,
        "expected finite Maxwell velocity slip near lower wall, got u={u_low_avg:.3}"
    );
    Ok(())
}

#[test]
fn body_fitted_sphere_wedge_mach6_matches_rayleigh_pitot_and_gcl()
-> Result<(), Box<dyn std::error::Error>> {
    let gas = PlanetaryGas::earth_air(false);
    let r_body = 0.1;
    let mesh = UnstructuredMesh3D::body_fitted_sphere_wedge(
        r_body,
        0.16,
        16,
        12,
        1.5,
        0.04,
        FaceBoundary3D::AdiabaticWall {
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
    )?;
    let gcl = mesh.max_gcl_error();
    assert!(gcl < 1.0e-11, "body-fitted wedge GCL error {gcl:.3e}");

    let t_inf = 220.0;
    let p_inf = 5_000.0;
    let rho_inf = p_inf / (gas.gas_constant() * t_inf);
    let a_inf = (gas.gamma_tr(t_inf) * p_inf / rho_inf).sqrt();
    let mach = 6.0;
    let freestream = Primitive3D {
        density: rho_inf,
        velocity: [mach * a_inf, 0.0, 0.0],
        pressure: p_inf,
        temperature_tr: t_inf,
        temperature_v: t_inf,
    };
    let init = vec![freestream; mesh.num_cells()];
    let mut solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 0.0,
            seed: 5,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                pseudo_cfl: 20.0,
                preconditioned: false,
            },
            first_order_steps: 20,
        },
        gas,
        freestream,
        mesh,
        &init,
    )?;
    let mut diag = solver.diagnostics();
    for _ in 0..180 {
        diag = solver.step(None)?;
    }

    // Analytic Rayleigh-Pitot normal shock stagnation pressure ratio
    let gamma = gas.gamma_tr(t_inf);
    let m2 = mach * mach;
    let p02_over_pinf = (((gamma + 1.0).powi(2) * m2) / (4.0 * gamma * m2 - 2.0 * (gamma - 1.0)))
        .powf(gamma / (gamma - 1.0))
        * (1.0 - gamma + 2.0 * gamma * m2)
        / (gamma + 1.0);
    let p02_exact = p_inf * p02_over_pinf;
    let rel_err = (diag.max_wall_pressure_pa - p02_exact).abs() / p02_exact;
    assert!(
        rel_err < 0.10,
        "Mach 6 Rayleigh-Pitot error {rel_err:.4} >= 10% (p_wall={:.1}, p02={p02_exact:.1})",
        diag.max_wall_pressure_pa
    );
    Ok(())
}

#[test]
fn low_mach_flux_diff_lusgs_accelerates_convergence_over_explicit()
-> Result<(), Box<dyn std::error::Error>> {
    let mut gas = PlanetaryGas::earth_air(false);
    let t_ref = 288.15;
    let r = gas.gas_constant();
    let rho = 1.225;
    let p0 = rho * r * t_ref;
    let height = 1.0;
    let kn = 1.5e-3;
    let mu = kn * height * p0 / (0.5 * std::f64::consts::PI * r * t_ref).sqrt();
    gas.ref_viscosity_override = Some(mu);
    gas.ref_temperature_k = t_ref;
    let u_wall = 6.8; // M ~ 0.02
    let freestream = Primitive3D {
        density: rho,
        velocity: [0.5 * u_wall, 0.0, 0.0],
        pressure: p0,
        temperature_tr: t_ref,
        temperature_v: t_ref,
    };
    let bcs = periodic_x_symmetry_z(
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
    );
    let mesh = UnstructuredMesh3D::cartesian_box([0.0; 3], [0.4, height, 0.2], [2, 12, 1], bcs)?;
    let init = vec![freestream; mesh.num_cells()];

    let run_mode = |time_mode: TimeIntegrationMode| -> Result<f64, Box<dyn std::error::Error>> {
        let mut s = Ugkwp3DSolver::new(
            Ugkwp3DConfig {
                cfl: 0.4,
                reference_particle_mass: 0.0,
                seed: 3,
                turbulence_enabled: false,
                time_mode,
                first_order_steps: 2,
            },
            gas,
            freestream,
            mesh.clone(),
            &init,
        )?;
        for _ in 0..30 {
            s.step(None)?;
        }
        let mut err_sq = 0.0_f64;
        for (c, &w) in s.macros().iter().enumerate() {
            let p = gas.primitive(w, c)?;
            let y = s.mesh().cell_centers[c][1];
            let u_exact = u_wall * (y / height);
            let du = (p.velocity[0] - u_exact) / u_wall;
            err_sq += du * du;
        }
        Ok((err_sq / mesh.num_cells() as f64).sqrt())
    };

    let err_exp = run_mode(TimeIntegrationMode::ExplicitCfl)?;
    let err_imp = run_mode(TimeIntegrationMode::ImplicitSteadyLuSus {
        pseudo_cfl: 60.0,
        preconditioned: true,
    })?;
    assert!(
        err_imp < err_exp,
        "expected LU-SGS M=0.02 Couette velocity error ({err_imp:.3e}) < explicit ({err_exp:.3e})"
    );
    Ok(())
}

#[test]
fn octree_immersed_sphere_produces_physical_drag_and_wall_heating()
-> Result<(), Box<dyn std::error::Error>> {
    let gas = PlanetaryGas::earth_air(false);
    let body = SphereBody3D {
        center: [0.5, 0.5, 0.5],
        radius_m: 0.16,
        wall_temperature_k: Some(250.0),
        accommodation: 1.0,
    };
    let bcs = [
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Outflow,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
    ];
    let mesh = build_octree_mesh(
        OctreeAmrConfig {
            bounds_min: [0.0; 3],
            bounds_max: [1.0; 3],
            root_dims: [6, 4, 4],
            max_level: 1,
            refine_band_factor: 1.6,
            z_slab_2d: false,
        },
        &body,
        0.0,
        bcs,
    )?;
    let freestream = Primitive3D {
        density: 0.8,
        velocity: [600.0, 0.0, 0.0],
        pressure: 66_000.0,
        temperature_tr: 288.0,
        temperature_v: 288.0,
    };
    let init = vec![freestream; mesh.num_cells()];
    let mut solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 0.0,
            seed: 9,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ExplicitCfl,
            first_order_steps: 2,
        },
        gas,
        freestream,
        mesh,
        &init,
    )?;
    let mut diag = solver.diagnostics();
    for _ in 0..20 {
        diag = solver.step(Some(&body))?;
    }
    assert!(
        diag.force_n[0] > 0.0,
        "expected positive streamwise drag on immersed sphere, got {:?}",
        diag.force_n
    );
    assert!(
        diag.peak_wall_heat_flux_w_m2 > 0.0,
        "expected non-zero heat flux on cold immersed sphere"
    );
    Ok(())
}
