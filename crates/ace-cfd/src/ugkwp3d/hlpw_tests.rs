//! Quantitative HLPW-aligned verification suite for equilibrium WMLES (Spalding/Kader + Vreman),
//! Spalart (2006) SA-DDES shielding/wake switching, and solution-adaptive conservative octree AMR.

use super::turbulence::wall_model::spalding_y_plus_and_deriv;
use super::turbulence::{TurbulenceModel3D, WallModelConfig, evaluate_equilibrium_wall_model};
use super::{
    FaceBoundary3D, PlanetaryGas, PlanetaryGasPreset, Primitive3D, TimeIntegrationMode,
    Ugkwp3DConfig, Ugkwp3DSolver, UnstructuredMesh3D,
};

mod amr_ddes;

pub(super) fn air_sea_level(u: f64) -> (PlanetaryGas, Primitive3D) {
    let gas = PlanetaryGasPreset::EarthAir.into_gas(false);
    let prim = Primitive3D {
        density: 1.225,
        velocity: [u, 0.0, 0.0],
        pressure: 101_325.0,
        temperature_tr: 288.15,
        temperature_v: 288.15,
    };
    (gas, prim)
}

fn periodic_periodic() -> FaceBoundary3D {
    FaceBoundary3D::Periodic {
        partner_face: 0,
        shift: [0.0; 3],
    }
}

pub(super) fn assert_two_to_one_face_balance(mesh: &UnstructuredMesh3D) {
    for fid in 0..mesh.num_faces() {
        if let Some(nb) = mesh.face_neighbor[fid] {
            let o = mesh.face_owner[fid];
            let vo = mesh.cell_volumes[o];
            let vn = mesh.cell_volumes[nb];
            let ratio = (vo / vn).max(vn / vo);
            assert!(
                ratio <= 8.0 + 1.0e-6,
                "2:1 octree balance violated: volume ratio {ratio}"
            );
        }
    }
}

pub(super) fn totals(mesh: &UnstructuredMesh3D, macros: &[[f64; 6]]) -> [f64; 6] {
    let mut sum = [0.0_f64; 6];
    for c in 0..mesh.num_cells() {
        if mesh.cell_is_solid[c] {
            continue;
        }
        let v = mesh.cell_volumes[c];
        for m in 0..6 {
            sum[m] += v * macros[c][m];
        }
    }
    sum
}

#[test]
fn spalding_wall_model_recovers_sublayer_log_law_kader_heat_and_rarefied_limit() {
    let (gas, prim) = air_sea_level(50.0);
    let cfg = WallModelConfig::default();
    let mu_lam = gas.viscosity(prim.temperature_tr);
    let pr = gas.prandtl(prim.temperature_tr);
    let g = gas.gamma_tr(prim.temperature_tr);
    let cp = g * gas.gas_constant() / (g - 1.0);
    let kappa_lam = cp * mu_lam / pr;
    let d_n = 0.01_f64;

    for &target_yp in &[0.5_f64, 5.0, 15.0, 50.0, 200.0, 1_000.0] {
        let target_utau = target_yp * mu_lam / (prim.density * d_n);
        let u_tan = if target_yp <= 2.0 {
            target_utau * target_yp
        } else {
            let mut lo = 0.0_f64;
            let mut hi = 40.0_f64;
            for _ in 0..60 {
                let mid = 0.5 * (lo + hi);
                let (yp, _) = spalding_y_plus_and_deriv(mid, cfg.kappa, cfg.b_log);
                if yp < target_yp {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            target_utau * 0.5 * (lo + hi)
        };
        let state = evaluate_equilibrium_wall_model(gas, prim, u_tan, d_n, cfg);
        let (yp_chk, _) = spalding_y_plus_and_deriv(state.u_plus, cfg.kappa, cfg.b_log);
        let re_y = prim.density * u_tan * d_n / mu_lam;
        let spalding_res = (state.u_plus * yp_chk - re_y).abs() / re_y.max(1.0);
        assert!(spalding_res < 1.0e-10, "spalding res {spalding_res}");

        if target_yp <= 0.6 {
            assert!((state.mu_wall_eff / mu_lam - 1.0).abs() < 0.01);
            assert!((state.kappa_wall_eff / kappa_lam - 1.0).abs() < 0.02);
        }
        if target_yp >= 100.0 {
            let log_up = (1.0 / cfg.kappa) * target_yp.ln() + cfg.b_log;
            assert!((state.u_plus - log_up).abs() / log_up < 0.01);
            assert!(state.mu_wall_eff > 3.0 * mu_lam);
            assert!(state.kappa_wall_eff > 3.0 * kappa_lam);
        }
        println!(
            "[Spalding/Kader] y+={target_yp:6.1}: u+={:6.3}, mu_w/mu={:6.2}, k_w/k={:6.2}, res={spalding_res:.2e}",
            state.u_plus,
            state.mu_wall_eff / mu_lam,
            state.kappa_wall_eff / kappa_lam,
        );
    }

    let mut low_p = prim;
    low_p.pressure = 1.0;
    low_p.density = 1.0 / (gas.gas_constant() * low_p.temperature_tr);
    let state_kn = evaluate_equilibrium_wall_model(gas, low_p, 80.0, 1.0e-3, cfg);
    let mu_low = gas.viscosity(low_p.temperature_tr);
    assert!((state_kn.mu_wall_eff - mu_low).abs() / mu_low < 1.0e-6);
}

#[test]
fn vreman_sgs_vanishes_in_laminar_shear_and_activates_in_3d_taylor_green_vortex()
-> Result<(), Box<dyn std::error::Error>> {
    let (gas, mut prim) = air_sea_level(0.0);
    let u_top = 30.0;
    let h_dom = 1.0;
    let bcs = [
        periodic_periodic(),
        periodic_periodic(),
        FaceBoundary3D::AdiabaticWall {
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
        FaceBoundary3D::AdiabaticWall {
            velocity: [u_top, 0.0, 0.0],
            accommodation: 1.0,
        },
        periodic_periodic(),
        periodic_periodic(),
    ];
    let couette = UnstructuredMesh3D::cartesian_box([0.0; 3], [1.0, h_dom, 0.2], [4, 8, 2], bcs)?;
    let init_couette: Vec<Primitive3D> = couette
        .cell_centers
        .iter()
        .map(|c| {
            prim.velocity = [u_top * (c[1] / h_dom), 0.0, 0.0];
            prim
        })
        .collect();
    let solver_couette = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 0.0,
            seed: 7,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ExplicitCfl,
            first_order_steps: 0,
        },
        gas,
        prim,
        couette,
        &init_couette,
    )?
    .with_turbulence_model(TurbulenceModel3D::default_wmles());
    let max_couette_sgs = solver_couette
        .eddy_viscosity_ratio()
        .iter()
        .copied()
        .fold(0.0_f64, f64::max);
    assert!(
        max_couette_sgs < 1.0e-10,
        "Vreman SGS must vanish in pure shear, got {max_couette_sgs}"
    );

    let twopi = 2.0 * std::f64::consts::PI;
    let tgv_mesh = UnstructuredMesh3D::cartesian_box(
        [0.0; 3],
        [twopi; 3],
        [8, 8, 8],
        [periodic_periodic(); 6],
    )?;
    let u0 = 40.0;
    let (gas_tg, fs_tg) = air_sea_level(u0);
    let init_tgv: Vec<Primitive3D> = tgv_mesh
        .cell_centers
        .iter()
        .map(|&[x, y, z]| {
            let u = u0 * x.sin() * y.cos() * z.cos();
            let v = -u0 * x.cos() * y.sin() * z.cos();
            let p = fs_tg.pressure
                + (fs_tg.density * u0 * u0 / 16.0)
                    * ((2.0 * x).cos() + (2.0 * y).cos())
                    * ((2.0 * z).cos() + 2.0);
            Primitive3D {
                density: p / (gas_tg.gas_constant() * fs_tg.temperature_tr),
                velocity: [u, v, 0.0],
                pressure: p,
                temperature_tr: fs_tg.temperature_tr,
                temperature_v: fs_tg.temperature_tr,
            }
        })
        .collect();
    let mut tgv_solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.35,
            reference_particle_mass: 0.0,
            seed: 11,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ExplicitCfl,
            first_order_steps: 0,
        },
        gas_tg,
        fs_tg,
        tgv_mesh,
        &init_tgv,
    )?
    .with_turbulence_model(TurbulenceModel3D::default_wmles());

    let max_tgv_sgs = tgv_solver
        .eddy_viscosity_ratio()
        .iter()
        .copied()
        .fold(0.0_f64, f64::max);
    assert!(max_tgv_sgs > 10.0, "max_tgv_sgs={max_tgv_sgs}");
    let ke = |s: &Ugkwp3DSolver| -> f64 {
        s.macros()
            .iter()
            .zip(&s.mesh().cell_volumes)
            .map(|(w, &vol)| {
                let r = w[0].max(1.0e-30);
                vol * 0.5 * (w[1] * w[1] + w[2] * w[2] + w[3] * w[3]) / r
            })
            .sum()
    };
    let ke0 = ke(&tgv_solver);
    for _ in 0..8 {
        let diag = tgv_solver.step(None)?;
        assert!(diag.residual_l2.is_finite());
    }
    let ke_final = ke(&tgv_solver);
    println!(
        "[Vreman SGS] couette_max_sgs={max_couette_sgs:.2e}, tgv_max_sgs={max_tgv_sgs:.2}, KE {ke0:.3}->{ke_final:.3}"
    );
    assert!(ke_final < ke0 && ke_final > 0.0);
    Ok(())
}

#[test]
fn wmles_coarse_high_re_channel_recovers_turbulent_wall_shear()
-> Result<(), Box<dyn std::error::Error>> {
    let (gas, prim) = air_sea_level(60.0);
    let bcs = [
        periodic_periodic(),
        periodic_periodic(),
        FaceBoundary3D::AdiabaticWall {
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
        FaceBoundary3D::AdiabaticWall {
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
        periodic_periodic(),
        periodic_periodic(),
    ];
    let run_coarse = |model: TurbulenceModel3D| -> Result<f64, Box<dyn std::error::Error>> {
        let mesh = UnstructuredMesh3D::cartesian_box([0.0; 3], [1.0, 0.2, 0.2], [4, 4, 2], bcs)?;
        let init = vec![prim; mesh.num_cells()];
        let mut solver = Ugkwp3DSolver::new(
            Ugkwp3DConfig {
                cfl: 0.4,
                reference_particle_mass: 0.0,
                seed: 3,
                turbulence_enabled: false,
                time_mode: TimeIntegrationMode::ExplicitCfl,
                first_order_steps: 0,
            },
            gas,
            prim,
            mesh,
            &init,
        )?
        .with_turbulence_model(model);
        let mut fx = 0.0;
        for _ in 0..4 {
            fx = solver.step(None)?.force_n[0];
        }
        Ok(fx)
    };
    let drag_lam = run_coarse(TurbulenceModel3D::Laminar)?;
    let drag_wmles = run_coarse(TurbulenceModel3D::default_wmles())?;
    println!(
        "[Coarse WMLES channel] drag_lam={drag_lam:.4} N, drag_wmles={drag_wmles:.4} N (ratio={:.1}x)",
        drag_wmles / drag_lam.max(1.0e-30)
    );
    assert!(drag_wmles > 5.0 * drag_lam);
    Ok(())
}
