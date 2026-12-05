use rayon::prelude::*;

use super::mesh::UnstructuredMesh3D;
use super::reconstruct::Reconstruction3D;
use super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};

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

/// Negative-robust Spalart-Allmaras (SA-neg) eddy-viscosity state coupled via `tau_eff = mu_eff / p`.
#[derive(Debug, Clone)]
pub(crate) struct SaTurbulence3D {
    pub nu_tilde: Vec<f64>,
    pub enabled: bool,
}

impl SaTurbulence3D {
    pub(crate) fn new(
        mesh: &UnstructuredMesh3D,
        gas: PlanetaryGas,
        freestream: Primitive3D,
        enabled: bool,
    ) -> Self {
        let nu_fs = gas.viscosity(freestream.temperature_tr) / freestream.density.max(1.0e-30);
        let init = if enabled { 3.0 * nu_fs } else { 0.0 };
        let nu_tilde = (0..mesh.num_cells())
            .map(|c| if mesh.cell_is_solid[c] { 0.0 } else { init })
            .collect();
        Self { nu_tilde, enabled }
    }

    /// Computes laminar + rarefied-damped turbulent effective viscosity per cell.
    pub(crate) fn effective_viscosities(
        &self,
        mesh: &UnstructuredMesh3D,
        gas: PlanetaryGas,
        prims: &[Primitive3D],
    ) -> (Vec<f64>, Vec<f64>) {
        let n = mesh.num_cells();
        let out: Vec<(f64, f64)> = (0..n)
            .into_par_iter()
            .map(|i| {
                let p = prims[i];
                let mu_lam = gas.viscosity(p.temperature_tr);
                if !self.enabled || mesh.cell_is_solid[i] || self.nu_tilde[i] <= 0.0 {
                    return (mu_lam, 0.0);
                }
                let nu_lam = mu_lam / p.density.max(1.0e-30);
                let chi = self.nu_tilde[i] / nu_lam.max(1.0e-30);
                let chi3 = chi * chi * chi;
                let fv1 = chi3 / (chi3 + SA_CV1.powi(3));
                let mu_t_raw = p.density * self.nu_tilde[i] * fv1;
                // Smoothly attenuate eddy viscosity as local Knudsen enters slip/rarefied regime.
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

    /// Advances SA-neg `nu_tilde` over `dt` with point-implicit destruction clamping.
    pub(crate) fn step(
        &mut self,
        mesh: &UnstructuredMesh3D,
        gas: PlanetaryGas,
        prims: &[Primitive3D],
        macros: &[Conserved3D],
        rec: &Reconstruction3D,
        dt: f64,
    ) {
        if !self.enabled || dt <= 0.0 {
            return;
        }
        let n = mesh.num_cells();
        let old = self.nu_tilde.clone();
        let cw1 = sa_cw1();

        let updated: Vec<f64> = (0..n)
            .into_par_iter()
            .map(|c| {
                if mesh.cell_is_solid[c] {
                    return 0.0;
                }
                let p = prims[c];
                let nu = gas.viscosity(p.temperature_tr) / p.density.max(1.0e-30);
                let d = mesh.cell_wall_distance[c].max(1.0e-6);
                let nut = old[c];

                let rho_inv = 1.0 / p.density.max(1.0e-30);
                let g = &rec.gradients[c];
                let [u, v, w] = p.velocity;
                let du = [
                    (g[1][0] - u * g[0][0]) * rho_inv,
                    (g[1][1] - u * g[0][1]) * rho_inv,
                    (g[1][2] - u * g[0][2]) * rho_inv,
                ];
                let dv = [
                    (g[2][0] - v * g[0][0]) * rho_inv,
                    (g[2][1] - v * g[0][1]) * rho_inv,
                    (g[2][2] - v * g[0][2]) * rho_inv,
                ];
                let dw = [
                    (g[3][0] - w * g[0][0]) * rho_inv,
                    (g[3][1] - w * g[0][1]) * rho_inv,
                    (g[3][2] - w * g[0][2]) * rho_inv,
                ];
                let ox = dw[1] - dv[2];
                let oy = du[2] - dw[0];
                let oz = dv[0] - du[1];
                let omega = (ox * ox + oy * oy + oz * oz).sqrt();

                // Upwind advection + conservative diffusion across cell faces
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
                        let diff_coef = nu / SA_SIGMA;
                        adv_diff -= diff_coef * (nut / d) * af / vol;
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

                let (prod, dest_diag) = if nut >= 0.0 {
                    let chi = nut / nu.max(1.0e-30);
                    let chi3 = chi * chi * chi;
                    let fv1 = chi3 / (chi3 + SA_CV1.powi(3));
                    let fv2 = 1.0 - chi / (1.0 + chi * fv1);
                    let s_tilde =
                        (omega + nut * fv2 / (SA_KAPPA * SA_KAPPA * d * d)).max(0.3 * omega);
                    let r_sa =
                        (nut / (s_tilde.max(1.0e-30) * SA_KAPPA * SA_KAPPA * d * d)).min(10.0);
                    let g_sa = r_sa + SA_CW2 * (r_sa.powi(6) - r_sa);
                    let cw3_6 = SA_CW3.powi(6);
                    let fw = g_sa * ((1.0 + cw3_6) / (g_sa.powi(6) + cw3_6)).powf(1.0 / 6.0);
                    (SA_CB1 * s_tilde * nut, cw1 * fw * nut / (d * d))
                } else {
                    (SA_CB1 * omega * nut, 0.0)
                };

                let rhs = nut + dt * (adv_diff + cross + prod);
                (rhs / (1.0 + dt * dest_diag)).clamp(-10.0 * nu, 1.0e4 * nu)
            })
            .collect();
        self.nu_tilde = updated;
    }
}
