//! Multiscale turbulence & SGS closures for 3D UGKWP: SA-neg RANS, SA-DDES, and Vreman WMLES.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::mesh::UnstructuredMesh3D;
use super::reconstruct::Reconstruction3D;
use super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};

pub mod wall_model;
pub use wall_model::{WallModelConfig, WallModelState, evaluate_equilibrium_wall_model};

const SA_SIGMA: f64 = 2.0 / 3.0;
const SA_CB1: f64 = 0.135_5;
const SA_CB2: f64 = 0.622;
const SA_KAPPA: f64 = 0.41;
const SA_CV1: f64 = 7.1;
const SA_CW2: f64 = 0.3;
const SA_CW3: f64 = 2.0;

fn sa_cw1() -> f64 {
    SA_CB1 / (SA_KAPPA * SA_KAPPA) + (1.0 + SA_CB2) / SA_SIGMA
}

/// Turbulence, hybrid RANS-LES, and SGS closure selector for [`super::Ugkwp3DSolver`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "model", rename_all = "snake_case")]
pub enum TurbulenceModel3D {
    /// Pure molecular Navier–Stokes / kinetic gas without eddy viscosity.
    Laminar,
    /// Negative-robust Spalart–Allmaras RANS (steady / URANS).
    SpalartAllmarasRans,
    /// Spalart et al. (2006) Delayed Detached Eddy Simulation (SA-DDES).
    SpalartAllmarasDdes {
        /// Subgrid DES length-scale coefficient ($C_{\text{DES}} \approx 0.65$).
        c_des: f64,
    },
    /// Wall-Modeled LES combining the Vreman (2004) SGS closure with an equilibrium wall law.
    WmlesVreman {
        /// Vreman model coefficient ($c_V \approx 0.07$).
        vreman_c: f64,
        /// Equilibrium Spalding momentum + Kader thermal wall-model parameters.
        wall_model: WallModelConfig,
    },
}

impl TurbulenceModel3D {
    /// Standard Spalart et al. (2006) SA-DDES configuration ($C_{\text{DES}} = 0.65$).
    pub fn default_ddes() -> Self {
        Self::SpalartAllmarasDdes { c_des: 0.65 }
    }

    /// Standard Vreman (2004) WMLES configuration ($c_V = 0.07$) with Spalding/Kader wall model.
    pub fn default_wmles() -> Self {
        Self::WmlesVreman {
            vreman_c: 0.07,
            wall_model: WallModelConfig::default(),
        }
    }
}

/// Spalart (2006) DDES length scale $\tilde{d}$ and shielding factor $f_d \in [0, 1]$
/// ($f_d \to 0$ shields attached RANS boundary layers; $f_d \to 1$ activates LES in detached wakes).
#[allow(clippy::too_many_arguments)]
pub(crate) fn ddes_length_scale(
    d_wall: f64,
    delta_max: f64,
    nu_lam: f64,
    nu_t: f64,
    grad_u_norm: f64,
    fv1: f64,
    fv2: f64,
    c_des: f64,
) -> (f64, f64) {
    let d = d_wall.max(1.0e-6);
    let r_d = (nu_lam + nu_t) / (grad_u_norm.max(1.0e-12) * SA_KAPPA * SA_KAPPA * d * d);
    let f_d = 1.0 - (8.0 * r_d).powi(3).tanh();
    let psi_num = 1.0 - (SA_CB1 / (sa_cw1() * SA_KAPPA * SA_KAPPA * 0.424)) * fv2;
    let psi = (psi_num / fv1.max(1.0e-10)).clamp(1.0, 100.0).sqrt();
    let d_les = psi * c_des.max(0.05) * delta_max.max(1.0e-12);
    let d_tilde = (d - f_d * (d - d_les).max(0.0)).max(1.0e-6);
    (d_tilde, f_d)
}

/// Computes local Vreman (2004) SGS eddy viscosity $\nu_{\text{sgs}} = c_V \sqrt{B_\beta / \alpha_{ij}\alpha_{ij}}$
/// which identically vanishes in pure laminar shear flows.
pub(crate) fn vreman_sgs_viscosity(
    extents: [f64; 3],
    vel_grad: [[f64; 3]; 3],
    vreman_c: f64,
) -> f64 {
    let mut alpha_sq = 0.0_f64;
    for row in &vel_grad {
        for &val in row {
            alpha_sq += val * val;
        }
    }
    if alpha_sq <= 1.0e-24 || vreman_c <= 0.0 {
        return 0.0;
    }
    let mut beta = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in i..3 {
            let mut sum = 0.0_f64;
            for m in 0..3 {
                sum += extents[m] * extents[m] * vel_grad[i][m] * vel_grad[j][m];
            }
            beta[i][j] = sum;
            beta[j][i] = sum;
        }
    }
    let b_beta = (beta[0][0] * beta[1][1] - beta[0][1] * beta[0][1])
        + (beta[0][0] * beta[2][2] - beta[0][2] * beta[0][2])
        + (beta[1][1] * beta[2][2] - beta[1][2] * beta[1][2]);
    if b_beta <= 0.0 {
        return 0.0;
    }
    vreman_c * (b_beta / alpha_sq).sqrt()
}

/// Unified turbulence state managing SA-RANS, SA-DDES, and Vreman WMLES across the 3D mesh.
#[derive(Debug, Clone)]
pub(crate) struct SaTurbulence3D {
    pub model: TurbulenceModel3D,
    pub nu_tilde: Vec<f64>,
    pub ddes_fd: Vec<f64>,
}

impl SaTurbulence3D {
    pub(crate) fn new(
        mesh: &UnstructuredMesh3D,
        gas: PlanetaryGas,
        freestream: Primitive3D,
        model: TurbulenceModel3D,
    ) -> Self {
        let nu_fs = gas.viscosity(freestream.temperature_tr) / freestream.density.max(1.0e-30);
        let init = match model {
            TurbulenceModel3D::SpalartAllmarasRans
            | TurbulenceModel3D::SpalartAllmarasDdes { .. } => 3.0 * nu_fs,
            TurbulenceModel3D::Laminar | TurbulenceModel3D::WmlesVreman { .. } => 0.0,
        };
        let n = mesh.num_cells();
        let nu_tilde = (0..n)
            .map(|c| if mesh.cell_is_solid[c] { 0.0 } else { init })
            .collect();
        Self {
            model,
            nu_tilde,
            ddes_fd: vec![0.0; n],
        }
    }

    pub(crate) fn wall_model(&self) -> Option<WallModelConfig> {
        match self.model {
            TurbulenceModel3D::WmlesVreman { wall_model, .. } => Some(wall_model),
            _ => None,
        }
    }

    pub(crate) fn velocity_gradients(
        rec: &Reconstruction3D,
        prims: &[Primitive3D],
        c: usize,
    ) -> [[f64; 3]; 3] {
        let p = prims[c];
        let rho_inv = 1.0 / p.density.max(1.0e-30);
        let g = &rec.gradients[c];
        let [u, v, w] = p.velocity;
        [
            [
                (g[1][0] - u * g[0][0]) * rho_inv,
                (g[1][1] - u * g[0][1]) * rho_inv,
                (g[1][2] - u * g[0][2]) * rho_inv,
            ],
            [
                (g[2][0] - v * g[0][0]) * rho_inv,
                (g[2][1] - v * g[0][1]) * rho_inv,
                (g[2][2] - v * g[0][2]) * rho_inv,
            ],
            [
                (g[3][0] - w * g[0][0]) * rho_inv,
                (g[3][1] - w * g[0][1]) * rho_inv,
                (g[3][2] - w * g[0][2]) * rho_inv,
            ],
        ]
    }

    /// Computes laminar + rarefied-damped turbulent / SGS effective viscosity per cell.
    pub(crate) fn effective_viscosities(
        &self,
        mesh: &UnstructuredMesh3D,
        gas: PlanetaryGas,
        prims: &[Primitive3D],
        rec: Option<&Reconstruction3D>,
    ) -> (Vec<f64>, Vec<f64>) {
        let n = mesh.num_cells();
        let out: Vec<(f64, f64)> = (0..n)
            .into_par_iter()
            .map(|i| {
                let p = prims[i];
                let mu_lam = gas.viscosity(p.temperature_tr);
                if mesh.cell_is_solid[i] {
                    return (mu_lam, 0.0);
                }
                let mu_t_raw = match self.model {
                    TurbulenceModel3D::Laminar => return (mu_lam, 0.0),
                    TurbulenceModel3D::SpalartAllmarasRans
                    | TurbulenceModel3D::SpalartAllmarasDdes { .. } => {
                        if self.nu_tilde[i] <= 0.0 {
                            return (mu_lam, 0.0);
                        }
                        let nu_lam = mu_lam / p.density.max(1.0e-30);
                        let chi = self.nu_tilde[i] / nu_lam.max(1.0e-30);
                        let chi3 = chi * chi * chi;
                        let fv1 = chi3 / (chi3 + SA_CV1.powi(3));
                        p.density * self.nu_tilde[i] * fv1
                    }
                    TurbulenceModel3D::WmlesVreman { vreman_c, .. } => {
                        let Some(r) = rec else {
                            return (mu_lam, 0.0);
                        };
                        let vg = Self::velocity_gradients(r, prims, i);
                        let nu_sgs = vreman_sgs_viscosity(mesh.cell_extents(i), vg, vreman_c);
                        (p.density * nu_sgs).min(1.0e4 * mu_lam)
                    }
                };
                // Smoothly attenuate eddy/SGS viscosity as local Knudsen enters slip/rarefied regime.
                let wd = mesh.cell_wall_distance[i];
                let l_char = if wd < 1.0e5 {
                    wd.max(mesh.cell_size(i))
                } else {
                    mesh.cell_size(i)
                };
                let kn_loc = gas.mean_free_path(p) / l_char;
                let psi = (-((kn_loc / 1.0e-3).powi(2))).exp();
                let mu_t = psi * mu_t_raw;
                (mu_lam + mu_t, mu_t / mu_lam.max(1.0e-30))
            })
            .collect();
        let mut mu_eff = Vec::with_capacity(n);
        let mut ratio = Vec::with_capacity(n);
        for (m, r) in out {
            mu_eff.push(m);
            ratio.push(r);
        }
        (mu_eff, ratio)
    }

    /// Advances SA-neg / SA-DDES `nu_tilde` over `dt`; no-op for `Laminar` and `WmlesVreman`.
    pub(crate) fn step(
        &mut self,
        mesh: &UnstructuredMesh3D,
        gas: PlanetaryGas,
        prims: &[Primitive3D],
        macros: &[Conserved3D],
        rec: &Reconstruction3D,
        dt: f64,
    ) {
        let c_des = match self.model {
            TurbulenceModel3D::SpalartAllmarasRans => None,
            TurbulenceModel3D::SpalartAllmarasDdes { c_des } => Some(c_des),
            TurbulenceModel3D::Laminar | TurbulenceModel3D::WmlesVreman { .. } => return,
        };
        if dt <= 0.0 {
            return;
        }
        let n = mesh.num_cells();
        let old = self.nu_tilde.clone();
        let cw1 = sa_cw1();

        let results: Vec<(f64, f64)> = (0..n)
            .into_par_iter()
            .map(|c| {
                if mesh.cell_is_solid[c] {
                    return (0.0, 0.0);
                }
                let p = prims[c];
                let nu = gas.viscosity(p.temperature_tr) / p.density.max(1.0e-30);
                let d_wall = mesh.cell_wall_distance[c].max(1.0e-6);
                let nut = old[c];

                let vg = Self::velocity_gradients(rec, prims, c);
                let [u, v, w] = p.velocity;
                let ox = vg[2][1] - vg[1][2];
                let oy = vg[0][2] - vg[2][0];
                let oz = vg[1][0] - vg[0][1];
                let omega = (ox * ox + oy * oy + oz * oz).sqrt();
                let grad_u_norm = vg
                    .iter()
                    .flat_map(|row| row.iter())
                    .map(|&x| x * x)
                    .sum::<f64>()
                    .sqrt();

                let mut adv_diff = 0.0_f64;
                let mut grad_nu = [0.0_f64; 3];
                let mut nb_count = 0.0_f64;
                let vol = mesh.cell_volumes[c];
                for &fid in mesh.cell_faces(c) {
                    let sign = if mesh.face_owner[fid] == c { 1.0 } else { -1.0 };
                    let nb_opt = if mesh.face_owner[fid] == c {
                        mesh.face_neighbor[fid]
                    } else {
                        Some(mesh.face_owner[fid])
                    };
                    let nf = mesh.face_normals[fid];
                    let af = mesh.face_areas[fid];
                    let vn = sign * (u * nf[0] + v * nf[1] + w * nf[2]);
                    if let Some(nb) = nb_opt {
                        let nut_nb = if mesh.cell_is_solid[nb] { 0.0 } else { old[nb] };
                        let up = if vn >= 0.0 { nut } else { nut_nb };
                        adv_diff -= vn * up * af / vol;
                        let dx = ((mesh.cell_centers[nb][0] - mesh.cell_centers[c][0]).powi(2)
                            + (mesh.cell_centers[nb][1] - mesh.cell_centers[c][1]).powi(2)
                            + (mesh.cell_centers[nb][2] - mesh.cell_centers[c][2]).powi(2))
                        .sqrt()
                        .max(1.0e-12);
                        let diff_coef = (nu + 0.5 * (nut + nut_nb).max(0.0)) / SA_SIGMA;
                        adv_diff += diff_coef * ((nut_nb - nut) / dx) * af / vol;
                        for axis in 0..3 {
                            grad_nu[axis] += (nut_nb - nut)
                                * (mesh.cell_centers[nb][axis] - mesh.cell_centers[c][axis])
                                / (dx * dx);
                        }
                        nb_count += 1.0;
                    } else if mesh.face_boundary[fid].is_wall() {
                        adv_diff -= (nu / SA_SIGMA) * (nut / d_wall) * af / vol;
                    } else if vn < 0.0 {
                        let nut_fs = 3.0 * nu * (macros[c][0] / p.density.max(1.0e-30));
                        adv_diff -= vn * nut_fs * af / vol;
                    } else {
                        adv_diff -= vn * nut * af / vol;
                    }
                }
                if nb_count > 0.0 {
                    for g_axis in &mut grad_nu {
                        *g_axis /= nb_count;
                    }
                }
                let grad_sq =
                    grad_nu[0] * grad_nu[0] + grad_nu[1] * grad_nu[1] + grad_nu[2] * grad_nu[2];
                let cross = (SA_CB2 / SA_SIGMA) * grad_sq;

                let (d_eff, fd_val, prod, dest_diag) = if nut >= 0.0 {
                    let chi = nut / nu.max(1.0e-30);
                    let chi3 = chi * chi * chi;
                    let fv1 = chi3 / (chi3 + SA_CV1.powi(3));
                    let fv2 = 1.0 - chi / (1.0 + chi * fv1);
                    let (d_scale, fd) = match c_des {
                        Some(cd) => ddes_length_scale(
                            d_wall,
                            mesh.cell_max_edge(c),
                            nu,
                            nut * fv1,
                            grad_u_norm,
                            fv1,
                            fv2,
                            cd,
                        ),
                        None => (d_wall, 0.0),
                    };
                    let s_tilde = (omega + nut * fv2 / (SA_KAPPA * SA_KAPPA * d_scale * d_scale))
                        .max(0.3 * omega);
                    let r_sa = (nut
                        / (s_tilde.max(1.0e-30) * SA_KAPPA * SA_KAPPA * d_scale * d_scale))
                        .min(10.0);
                    let g_sa = r_sa + SA_CW2 * (r_sa.powi(6) - r_sa);
                    let cw3_6 = SA_CW3.powi(6);
                    let fw = g_sa * ((1.0 + cw3_6) / (g_sa.powi(6) + cw3_6)).powf(1.0 / 6.0);
                    (
                        d_scale,
                        fd,
                        SA_CB1 * s_tilde * nut,
                        cw1 * fw * nut / (d_scale * d_scale),
                    )
                } else {
                    (d_wall, 0.0, SA_CB1 * omega * nut, 0.0)
                };
                let _ = d_eff;
                let rhs = nut + dt * (adv_diff + cross + prod);
                (
                    (rhs / (1.0 + dt * dest_diag)).clamp(-10.0 * nu, 1.0e4 * nu),
                    fd_val,
                )
            })
            .collect();

        for (c, (nu_new, fd_new)) in results.into_iter().enumerate() {
            self.nu_tilde[c] = nu_new;
            self.ddes_fd[c] = fd_new;
        }
    }
}
