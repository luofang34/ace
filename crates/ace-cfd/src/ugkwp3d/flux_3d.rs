use rayon::prelude::*;

use super::mesh::{FaceBoundary3D, UnstructuredMesh3D};
use super::octree::BodySdf3D;
use super::reconstruct::{Reconstruction3D, evaluate_face_state};
use super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};
use crate::CfdError;
use crate::ugks::shakhov::{MultiscaleWeights, moments_full, moments_half_neg, moments_half_pos};

mod boundary;
mod tangential;
pub(crate) use boundary::local_basis;
use boundary::{BoundaryFaceGeom, boundary_wave_flux, half_flux_3d, to_global, to_local};
use tangential::{contract_a_transverse, project_tangential_gradients};

type FaceFluxItem = Result<(Conserved3D, Option<(usize, f64)>), CfdError>;

/// Per-face multiscale wave flux results and wall heat fluxes.
pub(crate) struct FaceFluxOutcome {
    pub fluxes: Vec<Conserved3D>,
    pub wall_heat_fluxes: Vec<(usize, f64)>,
}

/// Computes all 3D interior, periodic, IBM kinetic wall, and boundary UGKWP wave fluxes in parallel.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_face_wave_fluxes(
    mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    dt: f64,
    macros: &[Conserved3D],
    wave_rem: &[Conserved3D],
    mu_eff: &[f64],
    eddy_ratio: &[f64],
    rec: &Reconstruction3D,
    freestream: Primitive3D,
    body: Option<(&dyn BodySdf3D, f64)>,
    wall_model: Option<super::turbulence::WallModelConfig>,
) -> Result<FaceFluxOutcome, CfdError> {
    let n_faces = mesh.num_faces();
    let per_face: Vec<FaceFluxItem> = (0..n_faces)
        .into_par_iter()
        .map(|fid| {
            let owner = mesh.face_owner[fid];
            let bc = mesh.face_boundary[fid];
            let xf = mesh.face_centers[fid];
            let area = mesh.face_areas[fid];
            let normal = mesh.face_normals[fid];

            match bc {
                FaceBoundary3D::Interior => {
                    let Some(nb) = mesh.face_neighbor[fid] else {
                        return Ok(([0.0; 6], None));
                    };
                    let o_solid = mesh.cell_is_solid[owner];
                    let n_solid = mesh.cell_is_solid[nb];
                    if o_solid && n_solid {
                        return Ok(([0.0; 6], None));
                    }
                    // Immersed body fluid-solid interface: apply direct kinetic wall flux with zero mass leak.
                    if o_solid != n_solid {
                        let fluid = if o_solid { nb } else { owner };
                        let wall_normal = if o_solid {
                            [-normal[0], -normal[1], -normal[2]]
                        } else {
                            normal
                        };
                        let wall_bc = body.map_or(
                            FaceBoundary3D::AdiabaticWall {
                                velocity: [0.0; 3],
                                accommodation: 1.0,
                            },
                            |(b, t)| b.wall_boundary(t, xf),
                        );
                        let p_f = gas.primitive(macros[fluid], fluid)?;
                        let pr_f = effective_prandtl(gas, p_f.temperature_tr, eddy_ratio[fluid]);
                        let dn = cell_face_normal_dist(
                            mesh.cell_centers[fluid],
                            xf,
                            wall_normal,
                            mesh.cell_size(fluid),
                        );
                        let (flux_from_fluid, qw) = boundary_wave_flux(
                            gas,
                            BoundaryFaceGeom {
                                cell: fluid,
                                dt,
                                area,
                                normal: wall_normal,
                                normal_dist: dn,
                                mu_eff: mu_eff[fluid],
                                pr_eff: pr_f,
                                wall_model,
                                bc: wall_bc,
                            },
                            macros[fluid],
                            wave_rem[fluid],
                            freestream,
                        )?;
                        let flux_owner = if o_solid {
                            std::array::from_fn(|k| -flux_from_fluid[k])
                        } else {
                            flux_from_fluid
                        };
                        return Ok((flux_owner, wall_bc.is_wall().then_some((fid, qw))));
                    }

                    let wl = evaluate_face_state(
                        gas,
                        owner,
                        mesh.cell_centers[owner],
                        xf,
                        macros[owner],
                        rec,
                    );
                    let wr =
                        evaluate_face_state(gas, nb, mesh.cell_centers[nb], xf, macros[nb], rec);
                    let whl = evaluate_face_state(
                        gas,
                        owner,
                        mesh.cell_centers[owner],
                        xf,
                        wave_rem[owner],
                        rec,
                    );
                    let whr =
                        evaluate_face_state(gas, nb, mesh.cell_centers[nb], xf, wave_rem[nb], rec);
                    let d_l = face_cell_distance(mesh.cell_centers[owner], xf, normal);
                    let d_r = face_cell_distance(xf, mesh.cell_centers[nb], normal);
                    let mu_f = 0.5 * (mu_eff[owner] + mu_eff[nb]);
                    let ratio_f = 0.5 * (eddy_ratio[owner] + eddy_ratio[nb]);
                    let f = interior_gks_flux_3d(
                        gas,
                        GksInteriorInputs {
                            dt,
                            dist_l: d_l,
                            dist_r: d_r,
                            normal,
                            w_centers: (macros[owner], macros[nb]),
                            w_faces: (wl, wr),
                            wh_centers: (wave_rem[owner], wave_rem[nb]),
                            wh_faces: (whl, whr),
                            grads: (&rec.gradients[owner], &rec.gradients[nb]),
                            mu_face: mu_f,
                            eddy_ratio: ratio_f,
                            shock_sensor: rec.shock_sensor[owner].max(rec.shock_sensor[nb]),
                            owner,
                        },
                    )?;
                    Ok((std::array::from_fn(|c| area * f[c]), None))
                }
                FaceBoundary3D::Periodic { partner_face, .. } => {
                    let nb = mesh.face_owner[partner_face];
                    let mu_f = 0.5 * (mu_eff[owner] + mu_eff[nb]);
                    let ratio_f = 0.5 * (eddy_ratio[owner] + eddy_ratio[nb]);
                    let d_l = cell_face_normal_dist(
                        mesh.cell_centers[owner],
                        xf,
                        normal,
                        mesh.cell_size(owner),
                    );
                    let d_r = cell_face_normal_dist(
                        mesh.cell_centers[nb],
                        mesh.face_centers[partner_face],
                        mesh.face_normals[partner_face],
                        mesh.cell_size(nb),
                    );
                    let f = interior_gks_flux_3d(
                        gas,
                        GksInteriorInputs {
                            dt,
                            dist_l: d_l,
                            dist_r: d_r,
                            normal,
                            w_centers: (macros[owner], macros[nb]),
                            w_faces: (macros[owner], macros[nb]),
                            wh_centers: (wave_rem[owner], wave_rem[nb]),
                            wh_faces: (wave_rem[owner], wave_rem[nb]),
                            grads: (&rec.gradients[owner], &rec.gradients[nb]),
                            mu_face: mu_f,
                            eddy_ratio: ratio_f,
                            shock_sensor: rec.shock_sensor[owner].max(rec.shock_sensor[nb]),
                            owner,
                        },
                    )?;
                    Ok((std::array::from_fn(|c| area * f[c]), None))
                }
                _ => {
                    if mesh.cell_is_solid[owner] {
                        return Ok(([0.0; 6], None));
                    }
                    let p_o = gas.primitive(macros[owner], owner)?;
                    let pr_o = effective_prandtl(gas, p_o.temperature_tr, eddy_ratio[owner]);
                    let dn = cell_face_normal_dist(
                        mesh.cell_centers[owner],
                        xf,
                        normal,
                        mesh.cell_size(owner),
                    );
                    let (flux, qw) = boundary_wave_flux(
                        gas,
                        BoundaryFaceGeom {
                            cell: owner,
                            dt,
                            area,
                            normal,
                            normal_dist: dn,
                            mu_eff: mu_eff[owner],
                            pr_eff: pr_o,
                            wall_model,
                            bc,
                        },
                        macros[owner],
                        wave_rem[owner],
                        freestream,
                    )?;
                    let tag = bc.is_wall().then_some((fid, qw));
                    Ok((flux, tag))
                }
            }
        })
        .collect();

    let mut fluxes = Vec::with_capacity(n_faces);
    let mut wall_heat_fluxes = Vec::new();
    for item in per_face {
        let (f, w) = item?;
        fluxes.push(f);
        if let Some(pair) = w {
            wall_heat_fluxes.push(pair);
        }
    }
    Ok(FaceFluxOutcome {
        fluxes,
        wall_heat_fluxes,
    })
}

struct GksInteriorInputs<'a> {
    dt: f64,
    dist_l: f64,
    dist_r: f64,
    normal: [f64; 3],
    w_centers: (Conserved3D, Conserved3D),
    w_faces: (Conserved3D, Conserved3D),
    wh_centers: (Conserved3D, Conserved3D),
    wh_faces: (Conserved3D, Conserved3D),
    grads: (&'a [[f64; 3]; 6], &'a [[f64; 3]; 6]),
    mu_face: f64,
    eddy_ratio: f64,
    shock_sensor: f64,
    owner: usize,
}

fn interior_gks_flux_3d(
    gas: PlanetaryGas,
    inp: GksInteriorInputs<'_>,
) -> Result<Conserved3D, CfdError> {
    let (n, t1, t2) = local_basis(inp.normal);
    let wl = to_local(inp.w_faces.0, n, t1, t2);
    let wr = to_local(inp.w_faces.1, n, t1, t2);
    let wcl = to_local(inp.w_centers.0, n, t1, t2);
    let wcr = to_local(inp.w_centers.1, n, t1, t2);

    let pl = gas.primitive(wl, inp.owner)?;
    let pr = gas.primitive(wr, inp.owner)?;
    let k_rot = gas.rotational_dof();
    let lam_l = 0.5 * pl.density / pl.pressure;
    let lam_r = 0.5 * pr.density / pr.pressure;
    let mp = moments_half_pos(pl.velocity[0], lam_l);
    let mn = moments_half_neg(pr.velocity[0], lam_r);

    let w0_l = half_base_moment(pl, lam_l, k_rot, mp, 0, gas);
    let w0_r = half_base_moment(pr, lam_r, k_rot, mn, 0, gas);
    let w0_loc: Conserved3D = std::array::from_fn(|c| w0_l[c] + w0_r[c]);

    let p_jump = (pl.pressure - pr.pressure).abs() / (pl.pressure + pr.pressure);
    let dt = inp.dt;
    let d_l = inp.dist_l.max(1.0e-12);
    let d_r = inp.dist_r.max(1.0e-12);
    let wh_frac =
        ((inp.wh_faces.0[0] + inp.wh_faces.1[0]) / (wl[0] + wr[0]).max(1.0e-30)).clamp(0.0, 1.0);
    let mut flux_loc: Conserved3D = [0.0; 6];
    let (mw, prim0_temp) = if w0_loc[0] > 1.0e-24
        && let Ok(prim0) = gas.primitive(w0_loc, inp.owner)
    {
        let lam0 = 0.5 * prim0.density / prim0.pressure;
        let tau_visc = inp.mu_face / prim0.pressure.max(1.0e-30);
        let tau_num = tau_visc + 0.08 * p_jump.max(0.5 * inp.shock_sensor) * dt;
        let mw_num = MultiscaleWeights::compute(dt, tau_num.max(1.0e-30));
        let mw_phys = MultiscaleWeights::compute(dt, tau_visc.max(1.0e-30));

        let dw_l: Conserved3D = std::array::from_fn(|c| (w0_loc[c] - wcl[c]) / d_l);
        let dw_r: Conserved3D = std::array::from_fn(|c| (wcr[c] - w0_loc[c]) / d_r);
        let a_l = micro_slope_3d(prim0, lam0, k_rot, dw_l);
        let a_r = micro_slope_3d(prim0, lam0, k_rot, dw_r);

        let (gt1, gt2) = project_tangential_gradients(inp.grads.0, inp.grads.1, t1, t2);
        let a_t1 = micro_slope_3d(prim0, lam0, k_rot, to_local(gt1, n, t1, t2));
        let a_t2 = micro_slope_3d(prim0, lam0, k_rot, to_local(gt2, n, t1, t2));

        let m0_full = moments_full(prim0.velocity[0], lam0);
        let m0_pos = moments_half_pos(prim0.velocity[0], lam0);
        let m0_neg = moments_half_neg(prim0.velocity[0], lam0);

        // Full 3D time compatibility: -(dF_n/dn + dF_t1/dt1 + dF_t2/dt2)
        let fa_l1 = contract_a_3d(prim0, lam0, k_rot, a_l, m0_pos, 1, gas);
        let fa_r1 = contract_a_3d(prim0, lam0, k_rot, a_r, m0_neg, 1, gas);
        let fa_v0 = contract_a_transverse(prim0, lam0, k_rot, a_t1, m0_full, 0, 1, 0, gas);
        let fa_w0 = contract_a_transverse(prim0, lam0, k_rot, a_t2, m0_full, 0, 0, 1, gas);
        let dw_dt: Conserved3D =
            std::array::from_fn(|c| -(fa_l1[c] + fa_r1[c] + fa_v0[c] + fa_w0[c]));
        let a_t = micro_slope_3d(prim0, lam0, k_rot, dw_dt);

        let fg0 = half_flux_3d(prim0, lam0, k_rot, m0_full, gas);
        let fa_l2 = contract_a_3d(prim0, lam0, k_rot, a_l, m0_pos, 2, gas);
        let fa_r2 = contract_a_3d(prim0, lam0, k_rot, a_r, m0_neg, 2, gas);
        let fa_v1 = contract_a_transverse(prim0, lam0, k_rot, a_t1, m0_full, 1, 1, 0, gas);
        let fa_w1 = contract_a_transverse(prim0, lam0, k_rot, a_t2, m0_full, 1, 0, 1, gas);
        let fa_t1 = contract_a_3d(prim0, lam0, k_rot, a_t, m0_full, 1, gas);

        // Separate physical collision time tau_visc (viscous/heat fluxes) from numerical
        // shock-capturing collision time tau_num (Euler/free-transport weights, Xu 2001).
        let grad_flux: Conserved3D =
            std::array::from_fn(|c| fa_l2[c] + fa_r2[c] + fa_v1[c] + fa_w1[c]);
        let ce_frac = 1.0 - (-dt / tau_visc.max(1.0e-30)).exp();
        let tau_ce = tau_visc * ce_frac * wh_frac;
        let f_neq: Conserved3D = std::array::from_fn(|c| {
            mw_phys.mt2 * grad_flux[c] + mw_num.mt3 * fa_t1[c]
                - tau_ce * mw_phys.mt4 * (grad_flux[c] + fa_t1[c])
                + wh_frac * mw_phys.mt5 * (fa_v1[c] + fa_w1[c])
        });
        let w_ce = mw_phys.mt2 + wh_frac * mw_phys.mt5 - tau_ce * mw_phys.mt4;
        let grad_ce: Conserved3D = std::array::from_fn(|c| w_ce * (grad_flux[c] + fa_t1[c]));
        let [u0, v0, w0] = prim0.velocity;
        let q_bgk =
            (grad_ce[4] - grad_ce[5]) - (u0 * grad_ce[1] + v0 * grad_ce[2] + w0 * grad_ce[3]);
        let pr_eff = effective_prandtl(gas, prim0.temperature_tr, inp.eddy_ratio);
        let q_pr_fix = (1.0 / pr_eff - 1.0) * q_bgk;

        for c in 0..6 {
            flux_loc[c] = mw_num.mt1 * fg0[c] + f_neq[c];
        }
        flux_loc[4] += q_pr_fix;
        (mw_num, prim0.temperature_tr)
    } else {
        let p_avg = 0.5 * (pl.pressure + pr.pressure);
        let t_avg = 0.5 * (pl.temperature_tr + pr.temperature_tr);
        let tau0 = (inp.mu_face / p_avg.max(1.0e-30)).max(dt);
        (MultiscaleWeights::compute(dt, tau0), t_avg)
    };

    let wh_l = to_local(inp.wh_faces.0, n, t1, t2);
    let wh_r = to_local(inp.wh_faces.1, n, t1, t2);
    let wh_cl = to_local(inp.wh_centers.0, n, t1, t2);
    let wh_cr = to_local(inp.wh_centers.1, n, t1, t2);
    if wh_l[0] > 1.0e-18
        && let Ok(phl) = gas.primitive(wh_l, inp.owner)
    {
        let lam = 0.5 * phl.density / phl.pressure;
        let mp_h = moments_half_pos(phl.velocity[0], lam);
        let f0 = half_flux_3d(phl, lam, k_rot, mp_h, gas);
        let sh_l: Conserved3D = std::array::from_fn(|c| (wh_l[c] - wh_cl[c]) / d_l);
        let ah = micro_slope_3d(phl, lam, k_rot, sh_l);
        let fa = contract_a_3d(phl, lam, k_rot, ah, mp_h, 2, gas);
        for c in 0..6 {
            flux_loc[c] += mw.mt4 * f0[c] + mw.mt5 * fa[c];
        }
    }
    if wh_r[0] > 1.0e-18
        && let Ok(phr) = gas.primitive(wh_r, inp.owner)
    {
        let lam = 0.5 * phr.density / phr.pressure;
        let mn_h = moments_half_neg(phr.velocity[0], lam);
        let f0 = half_flux_3d(phr, lam, k_rot, mn_h, gas);
        let sh_r: Conserved3D = std::array::from_fn(|c| (wh_cr[c] - wh_r[c]) / d_r);
        let ah = micro_slope_3d(phr, lam, k_rot, sh_r);
        let fa = contract_a_3d(phr, lam, k_rot, ah, mn_h, 2, gas);
        for c in 0..6 {
            flux_loc[c] += mw.mt4 * f0[c] + mw.mt5 * fa[c];
        }
    }

    if gas.two_temperature {
        let ev_l = wcl[5] / wcl[0];
        let ev_r = wcr[5] / wcr[0];
        let dev_dn = (ev_r - ev_l) / (d_l + d_r);
        let dv = inp.mu_face / effective_prandtl(gas, prim0_temp, inp.eddy_ratio);
        let qv = -dt * dv * dev_dn;
        flux_loc[4] += qv;
        flux_loc[5] += qv;
    }

    Ok(to_global(flux_loc, n, t1, t2))
}

fn effective_prandtl(gas: PlanetaryGas, temp_k: f64, eddy_ratio: f64) -> f64 {
    let pr_lam = gas.prandtl(temp_k);
    if eddy_ratio <= 1.0e-12 {
        return pr_lam;
    }
    let inv_pr = (1.0 / pr_lam + eddy_ratio / 0.9) / (1.0 + eddy_ratio);
    (1.0 / inv_pr).clamp(0.1, 2.0)
}

fn face_cell_distance(c0: [f64; 3], c1: [f64; 3], n: [f64; 3]) -> f64 {
    let d = [c1[0] - c0[0], c1[1] - c0[1], c1[2] - c0[2]];
    let euclid = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2])
        .sqrt()
        .max(1.0e-12);
    let d_n = (d[0] * n[0] + d[1] * n[1] + d[2] * n[2]).abs();
    if d_n > 0.2 * euclid { d_n } else { euclid }
}

fn cell_face_normal_dist(cc: [f64; 3], xf: [f64; 3], n: [f64; 3], _h_fallback: f64) -> f64 {
    let dn = ((xf[0] - cc[0]) * n[0] + (xf[1] - cc[1]) * n[1] + (xf[2] - cc[2]) * n[2]).abs();
    dn.max(1.0e-12)
}

fn half_base_moment(
    p: Primitive3D,
    lam: f64,
    k_rot: f64,
    m: [f64; 7],
    pow: usize,
    gas: PlanetaryGas,
) -> Conserved3D {
    let rho = p.density;
    let [_, v, w] = p.velocity;
    let inv_2l = 0.5 / lam;
    let e_v = if gas.two_temperature {
        gas.vibrational_energy_eq(p.temperature_v)
    } else {
        0.0
    };
    let trans_rot = v * v + w * w + (2.0 + k_rot) * inv_2l;
    [
        rho * m[pow],
        rho * m[pow + 1],
        rho * v * m[pow],
        rho * w * m[pow],
        0.5 * rho * (m[pow + 2] + trans_rot * m[pow]) + rho * e_v * m[pow],
        rho * e_v * m[pow],
    ]
}

fn micro_slope_3d(p: Primitive3D, lam: f64, k_rot: f64, dw: Conserved3D) -> [f64; 5] {
    let inv_rho = 1.0 / p.density;
    let b0 = dw[0] * inv_rho;
    let b1 = dw[1] * inv_rho;
    let b2 = dw[2] * inv_rho;
    let b3 = dw[3] * inv_rho;
    let b4 = (dw[4] - dw[5]) * inv_rho;
    let [u, v, w] = p.velocity;
    let r1 = b1 - u * b0;
    let r2 = b2 - v * b0;
    let r3 = b3 - w * b0;
    let e_mean = 0.5 * (u * u + v * v + w * w) + (3.0 + k_rot) / (4.0 * lam);
    let r4 = 2.0 * (b4 - e_mean * b0) - 2.0 * (u * r1 + v * r2 + w * r3);
    let dof = 3.0 + k_rot;
    let a4 = (4.0 * lam * lam / dof) * r4;
    let a1 = 2.0 * lam * r1 - u * a4;
    let a2 = 2.0 * lam * r2 - v * a4;
    let a3 = 2.0 * lam * r3 - w * a4;
    let a0 = b0 - u * a1 - v * a2 - w * a3 - e_mean * a4;
    [a0, a1, a2, a3, a4]
}

fn contract_a_3d(
    p: Primitive3D,
    lam: f64,
    k_rot: f64,
    a: [f64; 5],
    m: [f64; 7],
    pow: usize,
    gas: PlanetaryGas,
) -> Conserved3D {
    contract_a_transverse(p, lam, k_rot, a, m, pow, 0, 0, gas)
}
