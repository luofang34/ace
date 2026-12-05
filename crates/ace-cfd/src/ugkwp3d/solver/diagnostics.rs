use rayon::prelude::*;

use super::super::mesh::{FaceBoundary3D, UnstructuredMesh3D};
use super::super::octree::BodySdf3D;
use super::super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};
use super::{Ugkwp3DDiagnostics, Ugkwp3DSolver};
use crate::CfdError;

impl Ugkwp3DSolver {
    pub(super) fn apply_ibm_ghosts(&mut self, body: Option<&dyn BodySdf3D>) {
        if self.mesh.ibm_ghosts.is_empty() {
            return;
        }
        let time_s = self.time_s;
        for g in &self.mesh.ibm_ghosts {
            let Ok(pf) = self.gas.primitive(self.macros[g.fluid_cell], g.fluid_cell) else {
                continue;
            };
            let v_wall = body.map_or([0.0; 3], |b| b.surface_velocity(g.boundary_point, time_s));
            let t_wall = body.map_or(pf.temperature_tr, |b| {
                match b.wall_boundary(time_s, g.boundary_point) {
                    FaceBoundary3D::IsothermalWall { temperature_k, .. } => temperature_k,
                    _ => pf.temperature_tr,
                }
            });
            let ghost_vel = [
                2.0 * v_wall[0] - pf.velocity[0],
                2.0 * v_wall[1] - pf.velocity[1],
                2.0 * v_wall[2] - pf.velocity[2],
            ];
            let _ = t_wall;
            self.macros[g.cell] = self.gas.conservative(Primitive3D {
                density: pf.density,
                velocity: ghost_vel,
                pressure: pf.pressure,
                temperature_tr: pf.temperature_tr,
                temperature_v: pf.temperature_v,
            });
            self.wave[g.cell] = self.macros[g.cell];
        }
    }

    pub(super) fn face_divergence(&self, face_fluxes: &[Conserved3D]) -> Vec<Conserved3D> {
        let mut div = vec![[0.0_f64; 6]; self.mesh.num_cells()];
        for (fid, f) in face_fluxes.iter().enumerate() {
            let owner = self.mesh.face_owner[fid];
            for k in 0..6 {
                div[owner][k] -= f[k];
            }
            if let Some(nb) = self.mesh.face_neighbor[fid] {
                for k in 0..6 {
                    div[nb][k] += f[k];
                }
            }
        }
        div
    }

    pub(super) fn pseudo_timesteps(
        &self,
        prims: &[Primitive3D],
        pseudo_cfl: f64,
        _preconditioned: bool,
        _dt_phys: Option<f64>,
    ) -> Vec<f64> {
        (0..self.mesh.num_cells())
            .into_par_iter()
            .map(|i| {
                if self.mesh.cell_is_solid[i] {
                    return 1.0e-6;
                }
                let p = prims[i];
                let h = self.mesh.cell_size(i);
                let spd = (p.velocity[0] * p.velocity[0]
                    + p.velocity[1] * p.velocity[1]
                    + p.velocity[2] * p.velocity[2])
                    .sqrt();
                let a = self.gas.sound_speed(p);
                let c_eff = spd + a;
                let pr = self.gas.prandtl(p.temperature_tr).clamp(0.1, 1.0);
                let visc = 2.0 * self.mu_eff[i] / (p.density * h * pr);
                (pseudo_cfl * h / (c_eff + visc).max(1.0e-12)).clamp(1.0e-12, 10.0)
            })
            .collect()
    }

    pub(super) fn apply_safe_increment(&mut self, dq: &[Conserved3D]) -> Result<f64, CfdError> {
        let mut sq = 0.0_f64;
        let mut cnt = 0usize;
        for c in 0..self.mesh.num_cells() {
            if self.mesh.cell_is_solid[c] {
                continue;
            }
            let mut scale = 1.0_f64;
            let mut accepted = self.macros[c];
            for _ in 0..14 {
                let cand: Conserved3D =
                    std::array::from_fn(|k| self.macros[c][k] + scale * dq[c][k]);
                if self.gas.primitive(cand, c).is_ok() {
                    accepted = cand;
                    break;
                }
                scale *= 0.5;
            }
            let dr = (accepted[0] - self.macros[c][0]) / self.freestream.density.max(1.0e-30);
            self.macros[c] = accepted;
            sq += dr * dr;
            cnt = cnt.wrapping_add(1);
        }
        Ok((sq / cnt.max(1) as f64).sqrt())
    }

    pub(super) fn compute_diagnostics(
        &self,
        residual_l2: f64,
        wall_heat_pairs: &[(usize, f64)],
        face_fluxes: &[Conserved3D],
        part_impulse: [f64; 3],
        part_heat: f64,
        step_dt: f64,
    ) -> Result<Ugkwp3DDiagnostics, CfdError> {
        let total_mass = compute_fluid_mass(&self.mesh, &self.macros);
        let wave_mass: f64 = (0..self.mesh.num_cells())
            .filter(|&c| !self.mesh.cell_is_solid[c])
            .map(|c| self.wave[c][0].max(0.0) * self.mesh.cell_volumes[c])
            .sum();
        let mean_wave_fraction = if total_mass > 0.0 {
            (wave_mass / total_mass).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let inv_dt = 1.0 / step_dt.max(1.0e-30);
        let mut force_n = [
            part_impulse[0] * inv_dt,
            part_impulse[1] * inv_dt,
            part_impulse[2] * inv_dt,
        ];
        let mut integrated_heating_w = part_heat * inv_dt;
        let mut peak_wall_heat_flux_w_m2 = 0.0_f64;
        let mut max_wall_pressure_pa = 0.0_f64;
        for &(fid, qw) in wall_heat_pairs {
            let area = self.mesh.face_areas[fid];
            let owner = self.mesh.face_owner[fid];
            let o_solid = self.mesh.cell_is_solid[owner];
            let fluid = if o_solid {
                self.mesh.face_neighbor[fid].unwrap_or(owner)
            } else {
                owner
            };
            let p = self.gas.primitive(self.macros[fluid], fluid)?;
            max_wall_pressure_pa = max_wall_pressure_pa.max(p.pressure);
            if let Some(f) = face_fluxes.get(fid) {
                let sign = if o_solid { -1.0 } else { 1.0 };
                for d in 0..3 {
                    force_n[d] += sign * f[d + 1] * inv_dt;
                }
            }
            integrated_heating_w += qw * area;
            peak_wall_heat_flux_w_m2 = peak_wall_heat_flux_w_m2.max(qw.abs());
        }
        Ok(Ugkwp3DDiagnostics {
            time_s: self.time_s,
            steps: self.steps,
            residual_l2,
            active_particles: self.particles.len(),
            mean_wave_fraction,
            total_mass,
            force_n,
            integrated_heating_w,
            peak_wall_heat_flux_w_m2,
            max_wall_pressure_pa,
        })
    }
}

pub(super) fn recover_prims(
    macros: &[Conserved3D],
    gas: PlanetaryGas,
) -> Result<Vec<Primitive3D>, CfdError> {
    macros
        .par_iter()
        .enumerate()
        .map(|(i, &w)| gas.primitive(w, i))
        .collect()
}

pub(super) fn compute_fluid_mass(mesh: &UnstructuredMesh3D, macros: &[Conserved3D]) -> f64 {
    (0..mesh.num_cells())
        .filter(|&c| !mesh.cell_is_solid[c])
        .map(|c| macros[c][0] * mesh.cell_volumes[c])
        .sum()
}
