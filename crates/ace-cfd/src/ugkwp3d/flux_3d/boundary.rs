use super::super::mesh::FaceBoundary3D;
use super::super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};
use super::super::turbulence::{WallModelConfig, evaluate_equilibrium_wall_model};
use crate::CfdError;
use crate::ugks::shakhov::{MultiscaleWeights, moments_full, moments_half_neg, moments_half_pos};

const STEFAN_BOLTZMANN: f64 = 5.670_374_419e-8;

pub(crate) struct BoundaryFaceGeom {
    pub cell: usize,
    pub dt: f64,
    pub area: f64,
    pub normal: [f64; 3],
    pub normal_dist: f64,
    pub mu_eff: f64,
    pub pr_eff: f64,
    pub wall_model: Option<WallModelConfig>,
    pub bc: FaceBoundary3D,
}

pub(crate) fn local_basis(n: [f64; 3]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let seed = if n[0].abs() <= n[1].abs() && n[0].abs() <= n[2].abs() {
        [1.0, 0.0, 0.0]
    } else if n[1].abs() <= n[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let t1_raw = [
        n[1] * seed[2] - n[2] * seed[1],
        n[2] * seed[0] - n[0] * seed[2],
        n[0] * seed[1] - n[1] * seed[0],
    ];
    let mag = (t1_raw[0] * t1_raw[0] + t1_raw[1] * t1_raw[1] + t1_raw[2] * t1_raw[2])
        .sqrt()
        .max(1.0e-30);
    let t1 = [t1_raw[0] / mag, t1_raw[1] / mag, t1_raw[2] / mag];
    let t2 = [
        n[1] * t1[2] - n[2] * t1[1],
        n[2] * t1[0] - n[0] * t1[2],
        n[0] * t1[1] - n[1] * t1[0],
    ];
    (n, t1, t2)
}

pub(crate) fn to_local(w: Conserved3D, n: [f64; 3], t1: [f64; 3], t2: [f64; 3]) -> Conserved3D {
    [
        w[0],
        w[1] * n[0] + w[2] * n[1] + w[3] * n[2],
        w[1] * t1[0] + w[2] * t1[1] + w[3] * t1[2],
        w[1] * t2[0] + w[2] * t2[1] + w[3] * t2[2],
        w[4],
        w[5],
    ]
}

pub(crate) fn to_global(f: Conserved3D, n: [f64; 3], t1: [f64; 3], t2: [f64; 3]) -> Conserved3D {
    [
        f[0],
        f[1] * n[0] + f[2] * t1[0] + f[3] * t2[0],
        f[1] * n[1] + f[2] * t1[1] + f[3] * t2[1],
        f[1] * n[2] + f[2] * t1[2] + f[3] * t2[2],
        f[4],
        f[5],
    ]
}

pub(crate) fn boundary_wave_flux(
    gas: PlanetaryGas,
    face: BoundaryFaceGeom,
    w_cell: Conserved3D,
    wh_cell: Conserved3D,
    freestream: Primitive3D,
) -> Result<(Conserved3D, f64), CfdError> {
    let BoundaryFaceGeom {
        cell,
        dt,
        area,
        normal,
        normal_dist,
        mu_eff,
        pr_eff,
        wall_model,
        bc,
    } = face;
    let (n, t1, t2) = local_basis(normal);
    let prim_c = gas.primitive(w_cell, cell)?;
    let tau = mu_eff / prim_c.pressure.max(1.0e-30);
    let mw = MultiscaleWeights::compute(dt, tau);

    let flux_loc = match bc {
        FaceBoundary3D::Symmetry => {
            let p_loc = to_local_prim(prim_c, n, t1, t2);
            let p_eq = Primitive3D {
                density: prim_c.density,
                velocity: [0.0, p_loc.velocity[1], p_loc.velocity[2]],
                ..p_loc
            };
            let fg = euler_flux_local(gas, p_eq);
            [0.0, dt * fg[1], 0.0, 0.0, 0.0, 0.0]
        }
        FaceBoundary3D::Outflow => {
            let mut sum = [0.0_f64; 6];
            let p_eq = to_local_prim(prim_c, n, t1, t2);
            let fg = euler_flux_local(gas, p_eq);
            for c in 0..6 {
                sum[c] += mw.mt1 * fg[c];
            }
            if wh_cell[0] > 1.0e-18
                && let Ok(ph) = gas.primitive(wh_cell, cell)
            {
                let fg_h = euler_flux_local(gas, to_local_prim(ph, n, t1, t2));
                for c in 0..6 {
                    sum[c] += mw.mt4 * fg_h[c];
                }
            }
            sum
        }
        FaceBoundary3D::Farfield => {
            let pl = to_local_prim(prim_c, n, t1, t2);
            let pr = to_local_prim(freestream, n, t1, t2);
            let lam_l = 0.5 * pl.density / pl.pressure;
            let lam_r = 0.5 * pr.density / pr.pressure;
            let k_rot = gas.rotational_dof();
            let mp = moments_half_pos(pl.velocity[0], lam_l);
            let mn = moments_half_neg(pr.velocity[0], lam_r);
            let fl = half_flux_3d(pl, lam_l, k_rot, mp, gas);
            let fr = half_flux_3d(pr, lam_r, k_rot, mn, gas);
            std::array::from_fn(|c| dt * (fl[c] + fr[c]))
        }
        FaceBoundary3D::IsothermalWall {
            temperature_k,
            velocity,
            accommodation,
        } => isothermal_wall_flux(
            gas,
            WallFluxArgs {
                cell,
                dt,
                mw,
                basis: (n, t1, t2),
                prim_c,
                wh_cell,
                wall_temp_k: temperature_k,
                wall_vel: velocity,
                accommodation,
                normal_dist,
                mu_eff,
                pr_eff,
                wall_model,
                adiabatic: false,
            },
        ),
        FaceBoundary3D::AdiabaticWall {
            velocity,
            accommodation,
        } => isothermal_wall_flux(
            gas,
            WallFluxArgs {
                cell,
                dt,
                mw,
                basis: (n, t1, t2),
                prim_c,
                wh_cell,
                wall_temp_k: prim_c.temperature_tr,
                wall_vel: velocity,
                accommodation,
                normal_dist,
                mu_eff,
                pr_eff,
                wall_model,
                adiabatic: true,
            },
        ),
        FaceBoundary3D::RadiativeWall {
            emissivity,
            ambient_temp_k,
            accommodation,
        } => {
            let mut tw = prim_c.temperature_tr.clamp(100.0, 8_000.0);
            let mut flux = [0.0_f64; 6];
            for _ in 0..10 {
                let args = WallFluxArgs {
                    cell,
                    dt,
                    mw,
                    basis: (n, t1, t2),
                    prim_c,
                    wh_cell,
                    wall_temp_k: tw,
                    wall_vel: [0.0; 3],
                    accommodation,
                    normal_dist,
                    mu_eff,
                    pr_eff,
                    wall_model,
                    adiabatic: false,
                };
                let f0 = isothermal_wall_flux(gas, args);
                let qw_in = f0[4] / dt.max(1.0e-30);
                let q_rad = emissivity * STEFAN_BOLTZMANN * (tw.powi(4) - ambient_temp_k.powi(4));
                let res = qw_in - q_rad;
                if res.abs() < 1.0e-3 {
                    flux = f0;
                    break;
                }
                let dtw = (tw * 1.0e-3).max(0.1);
                let f1 = isothermal_wall_flux(
                    gas,
                    WallFluxArgs {
                        wall_temp_k: tw + dtw,
                        ..args
                    },
                );
                let res1 = f1[4] / dt.max(1.0e-30)
                    - emissivity * STEFAN_BOLTZMANN * ((tw + dtw).powi(4) - ambient_temp_k.powi(4));
                let deriv = (res1 - res) / dtw;
                if deriv.abs() > 1.0e-12 {
                    tw = (tw - (res / deriv).clamp(-200.0, 200.0)).clamp(50.0, 12_000.0);
                }
                flux = f0;
            }
            flux
        }
        FaceBoundary3D::SupersonicInlet {
            density,
            velocity,
            pressure,
        } => {
            let mut p_in = freestream;
            p_in.density = density.max(1.0e-12);
            p_in.velocity = velocity;
            p_in.pressure = pressure.max(1.0);
            p_in.temperature_tr = (p_in.pressure / (p_in.density * gas.gas_constant())).max(50.0);
            p_in.temperature_v = p_in.temperature_tr;
            let pr = to_local_prim(p_in, n, t1, t2);
            let lam_r = 0.5 * pr.density / pr.pressure;
            let k_rot = gas.rotational_dof();
            let mr = moments_full(pr.velocity[0], lam_r);
            let fr = half_flux_3d(pr, lam_r, k_rot, mr, gas);
            std::array::from_fn(|c| dt * fr[c])
        }
        FaceBoundary3D::SubsonicPressureOutlet { back_pressure_pa } => {
            let mut p_out = prim_c;
            p_out.pressure = back_pressure_pa.max(1.0);
            p_out.density = (p_out.pressure
                / (gas.gas_constant() * p_out.temperature_tr.max(50.0)))
            .max(1.0e-12);
            let pr = to_local_prim(p_out, n, t1, t2);
            let fg = euler_flux_local(gas, pr);
            std::array::from_fn(|c| dt * fg[c])
        }
        FaceBoundary3D::ChokedMicroInjector {
            plenum_pressure_pa,
            plenum_temperature_k,
            area_ratio,
            ..
        } => {
            if prim_c.pressure >= plenum_pressure_pa {
                let p_eq = to_local_prim(prim_c, n, t1, t2);
                let fg = euler_flux_local(
                    gas,
                    Primitive3D {
                        velocity: [0.0, p_eq.velocity[1], p_eq.velocity[2]],
                        ..p_eq
                    },
                );
                [0.0, dt * fg[1], 0.0, 0.0, 0.0, 0.0]
            } else {
                let g = gas.gamma_tr(plenum_temperature_k);
                let t_in = plenum_temperature_k * (2.0 / (g + 1.0));
                let p_in = (plenum_pressure_pa * (2.0 / (g + 1.0)).powf(g / (g - 1.0)))
                    .max(prim_c.pressure);
                let u_n = (g * gas.gas_constant() * t_in).sqrt() * area_ratio.clamp(0.05, 1.0);
                let inj = Primitive3D {
                    density: p_in / (gas.gas_constant() * t_in),
                    velocity: [-u_n, 0.0, 0.0],
                    pressure: p_in,
                    temperature_tr: t_in,
                    temperature_v: t_in,
                };
                let fg = euler_flux_local(gas, inj);
                std::array::from_fn(|c| dt * fg[c])
            }
        }
        FaceBoundary3D::Interior | FaceBoundary3D::Periodic { .. } => [0.0; 6],
    };

    let global = to_global(flux_loc, n, t1, t2);
    let q_wall = if bc.is_wall() {
        flux_loc[4] / dt.max(1.0e-30)
    } else {
        0.0
    };
    Ok((std::array::from_fn(|c| area * global[c]), q_wall))
}

#[derive(Clone, Copy)]
struct WallFluxArgs {
    cell: usize,
    dt: f64,
    mw: MultiscaleWeights,
    basis: ([f64; 3], [f64; 3], [f64; 3]),
    prim_c: Primitive3D,
    wh_cell: Conserved3D,
    wall_temp_k: f64,
    wall_vel: [f64; 3],
    accommodation: f64,
    normal_dist: f64,
    mu_eff: f64,
    pr_eff: f64,
    wall_model: Option<WallModelConfig>,
    adiabatic: bool,
}

fn isothermal_wall_flux(gas: PlanetaryGas, a: WallFluxArgs) -> Conserved3D {
    let (n, t1, t2) = a.basis;
    let p_c_loc = to_local_prim(a.prim_c, n, t1, t2);
    let w_vel_loc = [
        a.wall_vel[0] * n[0] + a.wall_vel[1] * n[1] + a.wall_vel[2] * n[2],
        a.wall_vel[0] * t1[0] + a.wall_vel[1] * t1[1] + a.wall_vel[2] * t1[2],
        a.wall_vel[0] * t2[0] + a.wall_vel[1] * t2[1] + a.wall_vel[2] * t2[2],
    ];
    let sig = a.accommodation.clamp(0.0, 1.0);
    let mfp = gas.mean_free_path(a.prim_c);
    let slip_factor = (2.0 - sig) / sig.max(1.0e-6);
    let lam_slip = slip_factor * mfp;
    let g = gas.gamma_tr(a.prim_c.temperature_tr);
    let lam_jump = slip_factor * (2.0 * g / ((g + 1.0) * a.pr_eff)) * mfp;

    // Continuum-slip matched wall flux keyed on local wall Knudsen number mfp/d_n.
    let d_n = a.normal_dist.max(1.0e-12);
    let kn_w = mfp / d_n;
    let alpha_kin = if kn_w <= 0.25 {
        0.0
    } else {
        ((kn_w - 0.25) / (kn_w + 0.75)).powi(2).clamp(0.0, 1.0)
    };
    let u_rel_t1 = w_vel_loc[1] - p_c_loc.velocity[1];
    let u_rel_t2 = w_vel_loc[2] - p_c_loc.velocity[2];
    let cp = g * gas.gas_constant() / (g - 1.0);
    let (mu_wall, kappa_wall) = match a.wall_model {
        Some(wm_cfg) => {
            let u_tan = (u_rel_t1 * u_rel_t1 + u_rel_t2 * u_rel_t2).sqrt();
            let wm = evaluate_equilibrium_wall_model(gas, a.prim_c, u_tan, d_n, wm_cfg);
            (wm.mu_wall_eff, wm.kappa_wall_eff)
        }
        None => (a.mu_eff, cp * a.mu_eff / a.pr_eff.max(0.1)),
    };
    let shear_t1 = -sig * mu_wall * u_rel_t1 / (d_n + lam_slip);
    let shear_t2 = -sig * mu_wall * u_rel_t2 / (d_n + lam_slip);
    let q_cond = if a.adiabatic {
        0.0
    } else {
        -kappa_wall * (a.wall_temp_k - a.prim_c.temperature_tr) / (d_n + lam_jump)
    };
    let work = shear_t1 * w_vel_loc[1] + shear_t2 * w_vel_loc[2];
    let f_cont: Conserved3D = [
        0.0,
        a.dt * a.prim_c.pressure,
        a.dt * shear_t1,
        a.dt * shear_t2,
        a.dt * (q_cond + work),
        0.0,
    ];

    if alpha_kin <= 1.0e-6 {
        return f_cont;
    }

    let lam_c = 0.5 * p_c_loc.density / p_c_loc.pressure;
    let k_rot = gas.rotational_dof();
    let mp_c = moments_half_pos(p_c_loc.velocity[0], lam_c);
    let g_in = half_flux_3d(p_c_loc, lam_c, k_rot, mp_c, gas);
    let mut f_in: Conserved3D = std::array::from_fn(|c| a.mw.mt1 * g_in[c]);
    if a.wh_cell[0] > 1.0e-18
        && let Ok(ph) = gas.primitive(a.wh_cell, a.cell)
    {
        let p_h_loc = to_local_prim(ph, n, t1, t2);
        let lam_h = 0.5 * p_h_loc.density / p_h_loc.pressure;
        let mp_h = moments_half_pos(p_h_loc.velocity[0], lam_h);
        let fh_in = half_flux_3d(p_h_loc, lam_h, k_rot, mp_h, gas);
        for c in 0..6 {
            f_in[c] += a.mw.mt4 * fh_in[c];
        }
    }
    let wall_loc = Primitive3D {
        density: 1.0,
        velocity: w_vel_loc,
        pressure: gas.gas_constant() * a.wall_temp_k,
        temperature_tr: a.wall_temp_k,
        temperature_v: a.wall_temp_k,
    };
    let lam_w = 0.5 / (gas.gas_constant() * a.wall_temp_k);
    let mn_w = moments_half_neg(wall_loc.velocity[0], lam_w);
    let f_diff_unit = half_flux_3d(wall_loc, lam_w, k_rot, mn_w, gas);
    let rho_w = if f_diff_unit[0].abs() > 1.0e-30 {
        (-f_in[0] / f_diff_unit[0]).max(0.0)
    } else {
        0.0
    };
    let f_spec = [-f_in[0], f_in[1], -f_in[2], -f_in[3], -f_in[4], -f_in[5]];
    let f_diff: Conserved3D = std::array::from_fn(|c| rho_w * f_diff_unit[c]);
    let mut f_kin: Conserved3D = std::array::from_fn(|c| {
        if c == 0 {
            0.0
        } else {
            f_in[c] + sig * f_diff[c] + (1.0 - sig) * f_spec[c]
        }
    });
    if a.adiabatic {
        f_kin[4] = f_kin[1] * w_vel_loc[0] + f_kin[2] * w_vel_loc[1] + f_kin[3] * w_vel_loc[2];
        f_kin[5] = 0.0;
    }

    std::array::from_fn(|c| (1.0 - alpha_kin) * f_cont[c] + alpha_kin * f_kin[c])
}

pub(crate) fn to_local_prim(
    p: Primitive3D,
    n: [f64; 3],
    t1: [f64; 3],
    t2: [f64; 3],
) -> Primitive3D {
    let v = p.velocity;
    Primitive3D {
        velocity: [
            v[0] * n[0] + v[1] * n[1] + v[2] * n[2],
            v[0] * t1[0] + v[1] * t1[1] + v[2] * t1[2],
            v[0] * t2[0] + v[1] * t2[1] + v[2] * t2[2],
        ],
        ..p
    }
}

pub(crate) fn euler_flux_local(gas: PlanetaryGas, p: Primitive3D) -> Conserved3D {
    let lam = 0.5 * p.density / p.pressure;
    let m = moments_full(p.velocity[0], lam);
    half_flux_3d(p, lam, gas.rotational_dof(), m, gas)
}

pub(crate) fn half_flux_3d(
    p: Primitive3D,
    lam: f64,
    k_rot: f64,
    m: [f64; 7],
    gas: PlanetaryGas,
) -> Conserved3D {
    let rho = p.density;
    let [_, v, w] = p.velocity;
    let inv_2l = 0.5 / lam;
    let v2 = v * v + inv_2l;
    let w2 = w * w + inv_2l;
    let xi2 = k_rot * inv_2l;
    let e_v = if gas.two_temperature {
        gas.vibrational_energy_eq(p.temperature_v)
    } else {
        0.0
    };
    [
        rho * m[1],
        rho * m[2],
        rho * v * m[1],
        rho * w * m[1],
        0.5 * rho * (m[3] + (v2 + w2 + xi2) * m[1]) + rho * e_v * m[1],
        rho * e_v * m[1],
    ]
}
