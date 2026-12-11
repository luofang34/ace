use rayon::prelude::*;

use super::mesh::{FaceBoundary3D, UnstructuredMesh3D};
use super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};

pub(crate) struct ImplicitStep<'a> {
    pub dt_pseudo: &'a [f64],
    pub dt_phys: Option<f64>,
    pub preconditioned: bool,
}

struct CellPrecondDiag {
    d_base: f64,
    s_pseudo: f64,
    alpha_p: f64,
    r_v: Conserved3D,
    l_v: Conserved3D,
}

/// Matrix-free diagonally-dominant graph-colored LU-SGS solver with Weiss-Smith pseudo-time preconditioning.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lusgs_update(
    mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    macros: &[Conserved3D],
    prims: &[Primitive3D],
    mu_eff: &[f64],
    rhs: &[Conserved3D],
    step: ImplicitStep<'_>,
) -> Vec<Conserved3D> {
    let ImplicitStep {
        dt_pseudo,
        dt_phys,
        preconditioned,
    } = step;
    let n = mesh.num_cells();
    if n == 0 {
        return Vec::new();
    }

    let cell_mr2: Vec<f64> = (0..n)
        .into_par_iter()
        .map(|i| {
            if preconditioned && !mesh.cell_is_solid[i] {
                weiss_smith_mr2(mesh, gas, prims[i], mu_eff[i], i, dt_phys)
            } else {
                1.0
            }
        })
        .collect();

    let face_lam: Vec<f64> = (0..mesh.num_faces())
        .into_par_iter()
        .map(|fid| match mesh.face_boundary[fid] {
            FaceBoundary3D::Symmetry | FaceBoundary3D::Periodic { .. } => 0.0,
            _ => {
                let o = mesh.face_owner[fid];
                let mut lam = 0.0_f64;
                if !mesh.cell_is_solid[o] {
                    lam = lam.max(face_precond_spectral_radius(
                        gas,
                        prims[o],
                        mesh.face_normals[fid],
                        1.0,
                        mu_eff[o],
                        face_normal_span(mesh, fid, o),
                    ));
                }
                if let Some((nb, _)) = face_coupling_neighbor(mesh, fid, o)
                    && !mesh.cell_is_solid[nb]
                {
                    lam = lam.max(face_precond_spectral_radius(
                        gas,
                        prims[nb],
                        mesh.face_normals[fid],
                        1.0,
                        mu_eff[nb],
                        face_normal_span(mesh, fid, nb),
                    ));
                }
                lam
            }
        })
        .collect();

    let diag_params: Vec<CellPrecondDiag> = (0..n)
        .into_par_iter()
        .map(|i| {
            if mesh.cell_is_solid[i] {
                return CellPrecondDiag {
                    d_base: 1.0,
                    s_pseudo: 0.0,
                    alpha_p: 0.0,
                    r_v: [0.0; 6],
                    l_v: [0.0; 6],
                };
            }
            let p = prims[i];
            let vol = mesh.cell_volumes[i];
            let mut face_sum = 0.0_f64;
            for &fid in mesh.cell_faces(i) {
                if let Some((nb, _)) = face_coupling_neighbor(mesh, fid, i)
                    && mesh.cell_is_solid[nb]
                {
                    continue;
                }
                face_sum += 0.5 * face_lam[fid] * mesh.face_areas[fid];
            }
            let phys_term = dt_phys.map_or(0.0, |dtp| 1.5 * vol / dtp.max(1.0e-30));
            let s_pseudo = vol / dt_pseudo[i].max(1.0e-30);
            let alpha_p = if preconditioned {
                (1.0 / cell_mr2[i]) - 1.0
            } else {
                0.0
            };
            let (r_v, l_v) = weiss_smith_rank1(gas, p);
            CellPrecondDiag {
                d_base: phys_term + face_sum,
                s_pseudo,
                alpha_p,
                r_v,
                l_v,
            }
        })
        .collect();

    let cell_rank = &mesh.cell_color_rank;

    // Forward sweep across conflict-free color groups
    let mut q_star = vec![[0.0_f64; 6]; n];
    for (gid, grp) in mesh.color_groups.iter().enumerate() {
        let updates: Vec<(usize, Conserved3D)> = grp
            .par_iter()
            .map(|&c| {
                if mesh.cell_is_solid[c] {
                    return (c, [0.0; 6]);
                }
                let dp = &diag_params[c];
                let mut sum_l = [0.0_f64; 6];
                for &fid in mesh.cell_faces(c) {
                    if let Some((nb_id, sign)) = face_coupling_neighbor(mesh, fid, c)
                        && !mesh.cell_is_solid[nb_id]
                        && cell_rank[nb_id] < gid
                    {
                        let n_out = [
                            sign * mesh.face_normals[fid][0],
                            sign * mesh.face_normals[fid][1],
                            sign * mesh.face_normals[fid][2],
                        ];
                        let df = euler_flux_diff(
                            gas,
                            macros[nb_id],
                            prims[nb_id],
                            q_star[nb_id],
                            n_out,
                            nb_id,
                        );
                        let half_a = 0.5 * mesh.face_areas[fid];
                        for k in 0..6 {
                            sum_l[k] += half_a * (face_lam[fid] * q_star[nb_id][k] - df[k]);
                        }
                    }
                }
                let b: Conserved3D = std::array::from_fn(|k| rhs[c][k] + sum_l[k]);
                (
                    c,
                    sherman_morrison_solve(dp.d_base, dp.s_pseudo, dp.alpha_p, dp.r_v, dp.l_v, b),
                )
            })
            .collect();
        for (c, val) in updates {
            q_star[c] = val;
        }
    }

    // Backward sweep across reversed color groups
    let mut dq = q_star.clone();
    for (gid, grp) in mesh.color_groups.iter().enumerate().rev() {
        let updates: Vec<(usize, Conserved3D)> = grp
            .par_iter()
            .map(|&c| {
                if mesh.cell_is_solid[c] {
                    return (c, [0.0; 6]);
                }
                let dp = &diag_params[c];
                let mut sum_u = [0.0_f64; 6];
                for &fid in mesh.cell_faces(c) {
                    if let Some((nb_id, sign)) = face_coupling_neighbor(mesh, fid, c)
                        && !mesh.cell_is_solid[nb_id]
                        && cell_rank[nb_id] > gid
                    {
                        let n_out = [
                            sign * mesh.face_normals[fid][0],
                            sign * mesh.face_normals[fid][1],
                            sign * mesh.face_normals[fid][2],
                        ];
                        let df = euler_flux_diff(
                            gas,
                            macros[nb_id],
                            prims[nb_id],
                            dq[nb_id],
                            n_out,
                            nb_id,
                        );
                        let half_a = 0.5 * mesh.face_areas[fid];
                        for k in 0..6 {
                            sum_u[k] += half_a * (face_lam[fid] * dq[nb_id][k] - df[k]);
                        }
                    }
                }
                let corr = sherman_morrison_solve(
                    dp.d_base,
                    dp.s_pseudo,
                    dp.alpha_p,
                    dp.r_v,
                    dp.l_v,
                    sum_u,
                );
                (c, std::array::from_fn(|k| q_star[c][k] + corr[k]))
            })
            .collect();
        for (c, val) in updates {
            dq[c] = val;
        }
    }

    dq
}

fn face_coupling_neighbor(
    mesh: &UnstructuredMesh3D,
    fid: usize,
    cell: usize,
) -> Option<(usize, f64)> {
    if mesh.face_owner[fid] == cell {
        mesh.face_neighbor[fid].map(|nb| (nb, 1.0))
    } else {
        Some((mesh.face_owner[fid], -1.0))
    }
}

fn face_normal_span(mesh: &UnstructuredMesh3D, fid: usize, cell: usize) -> f64 {
    let xf = mesh.face_centers[fid];
    let cc = mesh.cell_centers[cell];
    let n = mesh.face_normals[fid];
    let dn = ((xf[0] - cc[0]) * n[0] + (xf[1] - cc[1]) * n[1] + (xf[2] - cc[2]) * n[2]).abs();
    (2.0 * dn).max(1.0e-12)
}

fn euler_flux_diff(
    gas: PlanetaryGas,
    w: Conserved3D,
    p: Primitive3D,
    dw: Conserved3D,
    n_out: [f64; 3],
    cell: usize,
) -> Conserved3D {
    let f0 = euler_flux_normal(w, p, n_out);
    for scale in [1.0_f64, 0.25, 0.05] {
        let w1: Conserved3D = std::array::from_fn(|k| w[k] + scale * dw[k]);
        if let Ok(p1) = gas.primitive(w1, cell) {
            let f1 = euler_flux_normal(w1, p1, n_out);
            return std::array::from_fn(|k| (f1[k] - f0[k]) / scale);
        }
    }
    [0.0; 6]
}

fn euler_flux_normal(w: Conserved3D, p: Primitive3D, n: [f64; 3]) -> Conserved3D {
    let vn = p.velocity[0] * n[0] + p.velocity[1] * n[1] + p.velocity[2] * n[2];
    [
        w[0] * vn,
        w[1] * vn + p.pressure * n[0],
        w[2] * vn + p.pressure * n[1],
        w[3] * vn + p.pressure * n[2],
        (w[4] + p.pressure) * vn,
        w[5] * vn,
    ]
}

pub(crate) fn weiss_smith_mr2(
    mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    p: Primitive3D,
    mu: f64,
    cell: usize,
    dt_phys: Option<f64>,
) -> f64 {
    let a = gas.sound_speed(p).max(1.0e-12);
    let speed2 = p.velocity[0] * p.velocity[0]
        + p.velocity[1] * p.velocity[1]
        + p.velocity[2] * p.velocity[2];
    let m2 = speed2 / (a * a);
    let h = mesh.cell_size(cell);
    let v_visc = mu / (p.density.max(1.0e-30) * h);
    let m_visc2 = (v_visc / a).powi(2);
    let m_unsteady2 = dt_phys.map_or(0.0, |dt| (h / (dt * a)).powi(2));
    m2.max(m_visc2).max(m_unsteady2).clamp(1.0e-3, 1.0)
}

fn face_precond_spectral_radius(
    gas: PlanetaryGas,
    p: Primitive3D,
    n: [f64; 3],
    mr2: f64,
    mu: f64,
    h: f64,
) -> f64 {
    let un = p.velocity[0] * n[0] + p.velocity[1] * n[1] + p.velocity[2] * n[2];
    let a = gas.sound_speed(p).max(1.0e-12);
    let c_prime =
        0.5 * ((1.0 + mr2) * un.abs() + (((1.0 - mr2) * un).powi(2) + 4.0 * mr2 * a * a).sqrt());
    let pr = gas.prandtl(p.temperature_tr).clamp(0.1, 1.0);
    let visc = 2.0 * mu / (p.density.max(1.0e-30) * h.max(1.0e-12) * pr);
    1.25 * c_prime + visc
}

fn weiss_smith_rank1(gas: PlanetaryGas, p: Primitive3D) -> (Conserved3D, Conserved3D) {
    let g = gas.gamma_tr(p.temperature_tr);
    let [u, v, w] = p.velocity;
    let q2 = 0.5 * (u * u + v * v + w * w);
    let wc = gas.conservative(p);
    let r_vec: Conserved3D = std::array::from_fn(|k| wc[k] / p.pressure.max(1.0e-30));
    let gm1 = g - 1.0;
    let l_vec: Conserved3D = [gm1 * q2, -gm1 * u, -gm1 * v, -gm1 * w, gm1, -gm1];
    (r_vec, l_vec)
}

fn sherman_morrison_solve(
    d_base: f64,
    s_pseudo: f64,
    alpha_p: f64,
    r_v: Conserved3D,
    l_v: Conserved3D,
    b: Conserved3D,
) -> Conserved3D {
    let diag = (d_base + s_pseudo).max(1.0e-30);
    if alpha_p.abs() <= 1.0e-12 {
        return std::array::from_fn(|k| b[k] / diag);
    }
    let lb: f64 = (0..6).map(|k| l_v[k] * b[k]).sum();
    let coeff = (s_pseudo * alpha_p * lb) / (diag + s_pseudo * alpha_p).max(1.0e-30);
    std::array::from_fn(|k| (b[k] - coeff * r_v[k]) / diag)
}
