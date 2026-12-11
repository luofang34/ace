//! Quantitative multi-regime accuracy and throughput benchmark for `ace_cfd::ugkwp3d`.

use std::time::Instant;

use ace_cfd::ugkwp3d::{
    FaceBoundary3D, PlanetaryGas, Primitive3D, TimeIntegrationMode, Ugkwp3DConfig, Ugkwp3DSolver,
    UnstructuredMesh3D,
};
use serde::Serialize;

#[derive(Serialize)]
struct CalibrationReport {
    fourier_earth_air_prandtl: FourierMetrics,
    couette_and_turbulent_channel: CouetteTurbMetrics,
    mach6_sphere_wedge_pitot: HypersonicWedgeMetrics,
    rarefied_kn05_couette: RarefiedMetrics,
}

#[derive(Serialize)]
struct FourierMetrics {
    q_num_w_m2: f64,
    q_exact_w_m2: f64,
    rel_err_pct: f64,
    wall_ms: f64,
    cell_steps_per_sec: f64,
}

#[derive(Serialize)]
struct CouetteTurbMetrics {
    tau_num_pa: f64,
    tau_exact_pa: f64,
    rel_err_pct: f64,
    turb_residual_l2: f64,
    turb_force_x_n: f64,
    wall_ms: f64,
    cell_steps_per_sec: f64,
}

#[derive(Serialize)]
struct HypersonicWedgeMetrics {
    gcl_err: f64,
    p_wall_max_pa: f64,
    p02_exact_pa: f64,
    pitot_err_pct: f64,
    wall_ms: f64,
    cell_steps_per_sec: f64,
}

#[derive(Serialize)]
struct RarefiedMetrics {
    mass_drift: f64,
    slip_ratio: f64,
    active_particles: usize,
    wall_ms: f64,
    cell_steps_per_sec: f64,
}

fn periodic_x_symmetry_z(bottom: FaceBoundary3D, top: FaceBoundary3D) -> [FaceBoundary3D; 6] {
    let p = FaceBoundary3D::Periodic {
        partner_face: 0,
        shift: [0.0; 3],
    };
    [
        p,
        p,
        bottom,
        top,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
    ]
}

fn rate(cells: usize, steps: usize, secs: f64) -> f64 {
    (cells * steps) as f64 / secs.max(1.0e-9)
}

fn run_fourier() -> Result<FourierMetrics, Box<dyn std::error::Error>> {
    let (t_cold, t_hot) = (300.0, 360.0);
    let t_mean = 0.5 * (t_cold + t_hot);
    let (height, kn) = (1.0, 2.5e-3);
    let mut gas = PlanetaryGas::earth_air(false);
    let r = gas.gas_constant();
    let p0 = r * t_mean;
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
    let mesh =
        UnstructuredMesh3D::stretched_channel([0.0; 3], [0.2, height, 0.2], [2, 12, 1], 1.2, bcs)?;
    let cells = mesh.num_cells();
    let init_prim = Primitive3D {
        density: 1.0,
        velocity: [0.0; 3],
        pressure: p0,
        temperature_tr: t_mean,
        temperature_v: t_mean,
    };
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
        &vec![init_prim; cells],
    )?;
    let steps = 450usize;
    let t0 = Instant::now();
    let mut diag = solver.diagnostics();
    for _ in 0..steps {
        diag = solver.step(None)?;
    }
    let elapsed = t0.elapsed().as_secs_f64();
    let g = gas.gamma_tr(t_mean);
    let kappa = mu * (g * r / (g - 1.0)) / gas.prandtl(t_mean);
    let q_exact = kappa * (t_hot - t_cold) / height;
    let q_num = diag.peak_wall_heat_flux_w_m2;
    Ok(FourierMetrics {
        q_num_w_m2: q_num,
        q_exact_w_m2: q_exact,
        rel_err_pct: 100.0 * (q_num - q_exact).abs() / q_exact,
        wall_ms: 1_000.0 * elapsed,
        cell_steps_per_sec: rate(cells, steps, elapsed),
    })
}

fn run_couette_and_turb() -> Result<CouetteTurbMetrics, Box<dyn std::error::Error>> {
    let mut gas = PlanetaryGas::argon();
    let (t_ref, height, u_wall, kn) = (273.15, 1.0, 35.0, 2.5e-3);
    let r = gas.gas_constant();
    let p0 = r * t_ref;
    let mu = kn * height * p0 / (0.5 * std::f64::consts::PI * r * t_ref).sqrt();
    gas.ref_viscosity_override = Some(mu);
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
    let mesh =
        UnstructuredMesh3D::stretched_channel([0.0; 3], [0.2, height, 0.2], [2, 12, 1], 1.2, bcs)?;
    let cells = mesh.num_cells();
    let init_prim = Primitive3D {
        density: 1.0,
        velocity: [0.5 * u_wall, 0.0, 0.0],
        pressure: p0,
        temperature_tr: t_ref,
        temperature_v: t_ref,
    };
    let mut solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.5,
            reference_particle_mass: 0.0,
            seed: 11,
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
        &vec![init_prim; cells],
    )?;
    let steps = 800usize;
    let t0 = Instant::now();
    for _ in 0..steps {
        solver.step(None)?;
    }
    let elapsed_c = t0.elapsed().as_secs_f64();
    let (mut bcell, mut min_y) = (0usize, f64::INFINITY);
    for (c, ctr) in solver.mesh().cell_centers.iter().enumerate() {
        if ctr[1] < min_y {
            min_y = ctr[1];
            bcell = c;
        }
    }
    let p_bot = gas.primitive(solver.macros()[bcell], bcell)?;
    let tau_num = mu * p_bot.velocity[0] / (min_y + gas.mean_free_path(p_bot));
    let tau_exact = mu * u_wall / height;

    // Low-Mach SA-neg turbulent channel pass
    let air = PlanetaryGas::earth_air(false);
    let fs = Primitive3D {
        density: 1.225,
        velocity: [20.0, 0.0, 0.0],
        pressure: 101_325.0,
        temperature_tr: 288.15,
        temperature_v: 288.15,
    };
    let tbcs = [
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
    let tmesh =
        UnstructuredMesh3D::stretched_channel([0.0; 3], [1.0, 0.4, 0.1], [12, 8, 1], 1.2, tbcs)?;
    let tcells = tmesh.num_cells();
    let mut turb = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.5,
            reference_particle_mass: 0.0,
            seed: 1,
            turbulence_enabled: true,
            time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                pseudo_cfl: 60.0,
                preconditioned: true,
            },
            first_order_steps: 2,
        },
        air,
        fs,
        tmesh,
        &vec![fs; tcells],
    )?;
    let tsteps = 40usize;
    let t1 = Instant::now();
    let mut tdiag = turb.diagnostics();
    for _ in 0..tsteps {
        tdiag = turb.step(None)?;
    }
    let elapsed_t = t1.elapsed().as_secs_f64();
    let total_sec = elapsed_c + elapsed_t;
    Ok(CouetteTurbMetrics {
        tau_num_pa: tau_num,
        tau_exact_pa: tau_exact,
        rel_err_pct: 100.0 * (tau_num - tau_exact).abs() / tau_exact,
        turb_residual_l2: tdiag.residual_l2,
        turb_force_x_n: tdiag.force_n[0],
        wall_ms: 1_000.0 * total_sec,
        cell_steps_per_sec: (cells * steps + tcells * tsteps) as f64 / total_sec.max(1.0e-9),
    })
}

fn run_mach6_wedge() -> Result<HypersonicWedgeMetrics, Box<dyn std::error::Error>> {
    let gas = PlanetaryGas::earth_air(false);
    let mesh = UnstructuredMesh3D::body_fitted_sphere_wedge(
        0.1,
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
    let gcl_err = mesh.max_gcl_error();
    let cells = mesh.num_cells();
    let (t_inf, p_inf, mach) = (220.0, 5_000.0, 6.0);
    let rho_inf = p_inf / (gas.gas_constant() * t_inf);
    let a_inf = (gas.gamma_tr(t_inf) * p_inf / rho_inf).sqrt();
    let fs = Primitive3D {
        density: rho_inf,
        velocity: [mach * a_inf, 0.0, 0.0],
        pressure: p_inf,
        temperature_tr: t_inf,
        temperature_v: t_inf,
    };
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
        fs,
        mesh,
        &vec![fs; cells],
    )?;
    let steps = 180usize;
    let t0 = Instant::now();
    let mut diag = solver.diagnostics();
    for _ in 0..steps {
        diag = solver.step(None)?;
    }
    let elapsed = t0.elapsed().as_secs_f64();
    let g = gas.gamma_tr(t_inf);
    let m2 = mach * mach;
    let p02_exact = p_inf
        * (((g + 1.0).powi(2) * m2) / (4.0 * g * m2 - 2.0 * (g - 1.0))).powf(g / (g - 1.0))
        * (1.0 - g + 2.0 * g * m2)
        / (g + 1.0);
    Ok(HypersonicWedgeMetrics {
        gcl_err,
        p_wall_max_pa: diag.max_wall_pressure_pa,
        p02_exact_pa: p02_exact,
        pitot_err_pct: 100.0 * (diag.max_wall_pressure_pa - p02_exact).abs() / p02_exact,
        wall_ms: 1_000.0 * elapsed,
        cell_steps_per_sec: rate(cells, steps, elapsed),
    })
}

fn run_rarefied() -> Result<RarefiedMetrics, Box<dyn std::error::Error>> {
    let mut gas = PlanetaryGas::argon();
    let (t_ref, height, u_wall, kn) = (273.15, 1.0, 35.0, 0.5);
    let r = gas.gas_constant();
    let p0 = r * t_ref;
    let mu = kn * height * p0 / (0.5 * std::f64::consts::PI * r * t_ref).sqrt();
    gas.ref_viscosity_override = Some(mu);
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
    let mesh = UnstructuredMesh3D::cartesian_box([0.0; 3], [0.2, height, 0.2], [2, 10, 1], bcs)?;
    let cells = mesh.num_cells();
    let init_prim = Primitive3D {
        density: 1.0,
        velocity: [0.5 * u_wall, 0.0, 0.0],
        pressure: p0,
        temperature_tr: t_ref,
        temperature_v: t_ref,
    };
    let mut solver = Ugkwp3DSolver::new(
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
        mesh,
        &vec![init_prim; cells],
    )?;
    let m0 = solver.diagnostics().total_mass;
    let steps = 100usize;
    let t0 = Instant::now();
    let (mut diag, mut u_sum, mut cnt) = (solver.diagnostics(), 0.0_f64, 0usize);
    for idx in 0..steps {
        diag = solver.step(None)?;
        if idx >= 40 {
            let p0_c = gas.primitive(solver.macros()[0], 0)?;
            let p1_c = gas.primitive(solver.macros()[1], 1)?;
            u_sum += 0.5 * (p0_c.velocity[0] + p1_c.velocity[0]);
            cnt = cnt.wrapping_add(1);
        }
    }
    let elapsed = t0.elapsed().as_secs_f64();
    Ok(RarefiedMetrics {
        mass_drift: (diag.total_mass - m0).abs() / m0,
        slip_ratio: (u_sum / cnt.max(1) as f64) / u_wall,
        active_particles: diag.active_particles,
        wall_ms: 1_000.0 * elapsed,
        cell_steps_per_sec: rate(cells, steps, elapsed),
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let report = CalibrationReport {
        fourier_earth_air_prandtl: run_fourier()?,
        couette_and_turbulent_channel: run_couette_and_turb()?,
        mach6_sphere_wedge_pitot: run_mach6_wedge()?,
        rarefied_kn05_couette: run_rarefied()?,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
