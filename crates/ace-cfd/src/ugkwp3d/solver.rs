use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::flux_3d::compute_face_wave_fluxes;
use super::implicit::{ImplicitStep, lusgs_update};
use super::mesh::UnstructuredMesh3D;
use super::octree::BodySdf3D;
use super::particles_3d::{Particle3D, sample_wave_particles_3d, stream_particles_3d};
use super::reconstruct::compute_reconstruction;
use super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};
use super::turbulence::SaTurbulence3D;
use crate::CfdError;

mod diagnostics;
use diagnostics::{compute_fluid_mass, recover_prims};

/// Time-integration strategy for the unified 3D UGKWP solver.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TimeIntegrationMode {
    /// Explicit CFL-limited multiscale UGKWP wave-particle evolution.
    ExplicitCfl,
    /// Matrix-free Weiss-Smith preconditioned implicit LU-SGS for rapid steady continuum convergence.
    ImplicitSteadyLuSus {
        /// Pseudo-time Courant number (e.g. `20.0..=200.0`).
        pseudo_cfl: f64,
        /// Enable Weiss-Smith low-Mach preconditioning for $M \to 0$.
        preconditioned: bool,
    },
    /// Dual-time BDF2 physical stepping with inner preconditioned LU-SGS sub-iterations.
    ImplicitDualTimeBdf2 {
        /// Outer physical time step $\Delta t_{\text{phys}}$ in seconds.
        physical_dt: f64,
        /// Number of inner LU-SGS sub-iterations per physical step.
        inner_iters: usize,
        /// Inner pseudo-time Courant number.
        pseudo_cfl: f64,
        /// Enable Weiss-Smith low-Mach preconditioning.
        preconditioned: bool,
    },
}

/// Configuration for [`Ugkwp3DSolver`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ugkwp3DConfig {
    /// Acoustic/particle Courant number for explicit flux timescale (`0 < cfl <= 0.8`).
    pub cfl: f64,
    /// Reference simulation particle mass in kg (`<= 0` disables particle spawning).
    pub reference_particle_mass: f64,
    /// Deterministic seed shared across parallel workers.
    pub seed: u64,
    /// Enable SA-neg eddy-viscosity turbulence (automatically attenuated at $\mathrm{Kn} \gtrsim 10^{-3}$).
    pub turbulence_enabled: bool,
    /// Explicit or preconditioned implicit integration strategy.
    pub time_mode: TimeIntegrationMode,
    /// Number of initial first-order steps before second-order WLSQ reconstruction.
    pub first_order_steps: usize,
}

/// Summary scalar diagnostics emitted every step by [`Ugkwp3DSolver`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ugkwp3DDiagnostics {
    /// Simulation physical time in seconds.
    pub time_s: f64,
    /// Completed solver steps.
    pub steps: usize,
    /// Dimensionless L2 density change normalized by freestream density.
    pub residual_l2: f64,
    /// Number of active kinetic simulation particles.
    pub active_particles: usize,
    /// Fluid-volume-averaged continuous wave mass fraction (`1.0` in continuum).
    pub mean_wave_fraction: f64,
    /// Total fluid domain mass in kg.
    pub total_mass: f64,
    /// Integrated force `[Fx, Fy, Fz]` in N acting on walls / immersed body.
    pub force_n: [f64; 3],
    /// Integrated wall heat rate in W (positive into wall).
    pub integrated_heating_w: f64,
    /// Peak wall heat flux in $\text{W/m}^2$.
    pub peak_wall_heat_flux_w_m2: f64,
    /// Peak wall pressure in Pa.
    pub max_wall_pressure_pa: f64,
}

/// Unified 3D Unstructured / Octree AMR Implicit Turbulent Multi-Temperature UGKWP solver.
#[derive(Debug, Clone)]
pub struct Ugkwp3DSolver {
    pub(crate) config: Ugkwp3DConfig,
    pub(crate) gas: PlanetaryGas,
    pub(crate) freestream: Primitive3D,
    pub(crate) mesh: UnstructuredMesh3D,
    pub(crate) macros: Vec<Conserved3D>,
    pub(crate) macros_prev: Vec<Conserved3D>,
    pub(crate) wave: Vec<Conserved3D>,
    pub(crate) particles: Vec<Particle3D>,
    pub(crate) turbulence: SaTurbulence3D,
    pub(crate) mu_eff: Vec<f64>,
    pub(crate) eddy_ratio: Vec<f64>,
    pub(crate) time_s: f64,
    pub(crate) steps: usize,
    pub(crate) last_diag: Ugkwp3DDiagnostics,
}

impl Ugkwp3DSolver {
    /// Initializes the unified 3D solver on `mesh` with per-cell initial primitive states.
    pub fn new(
        config: Ugkwp3DConfig,
        gas: PlanetaryGas,
        freestream: Primitive3D,
        mesh: UnstructuredMesh3D,
        initial: &[Primitive3D],
    ) -> Result<Self, CfdError> {
        gas.validate()?;
        if !config.cfl.is_finite() || config.cfl <= 0.0 || config.cfl > 0.85 {
            return Err(CfdError::Configuration(
                "Ugkwp3DConfig cfl must lie in (0, 0.85]".into(),
            ));
        }
        if initial.len() != mesh.num_cells() {
            return Err(CfdError::Configuration(
                "initial primitive slice length must match mesh.num_cells()".into(),
            ));
        }
        let macros: Vec<Conserved3D> = initial
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let w = gas.conservative(p);
                let _ = gas.primitive(w, i)?;
                Ok(w)
            })
            .collect::<Result<Vec<_>, CfdError>>()?;
        let wave = macros.clone();
        let macros_prev = macros.clone();
        let turbulence = SaTurbulence3D::new(&mesh, gas, freestream, config.turbulence_enabled);
        let prims = recover_prims(&macros, gas)?;
        let (mu_eff, eddy_ratio) = turbulence.effective_viscosities(&mesh, gas, &prims);
        let total_mass = compute_fluid_mass(&mesh, &macros);
        let last_diag = Ugkwp3DDiagnostics {
            time_s: 0.0,
            steps: 0,
            residual_l2: 1.0,
            active_particles: 0,
            mean_wave_fraction: 1.0,
            total_mass,
            force_n: [0.0; 3],
            integrated_heating_w: 0.0,
            peak_wall_heat_flux_w_m2: 0.0,
            max_wall_pressure_pa: freestream.pressure,
        };
        Ok(Self {
            config,
            gas,
            freestream,
            mesh,
            macros,
            macros_prev,
            wave,
            particles: Vec::new(),
            turbulence,
            mu_eff,
            eddy_ratio,
            time_s: 0.0,
            steps: 0,
            last_diag,
        })
    }

    /// Borrows the underlying mesh topology.
    pub fn mesh(&self) -> &UnstructuredMesh3D {
        &self.mesh
    }

    /// Borrows the current conservative state vectors.
    pub fn macros(&self) -> &[Conserved3D] {
        &self.macros
    }

    /// Borrows the latest step diagnostics.
    pub fn diagnostics(&self) -> Ugkwp3DDiagnostics {
        self.last_diag
    }

    /// Advances one time step, using preconditioned implicit LU-SGS in continuum cells
    /// or full wave-particle UGKWP when adaptive particles / rarefied effects are active.
    pub fn step(&mut self, body: Option<&dyn BodySdf3D>) -> Result<Ugkwp3DDiagnostics, CfdError> {
        let n = self.mesh.num_cells();
        self.apply_ibm_ghosts(body);
        let prims = recover_prims(&self.macros, self.gas)?;
        let first_order = self.steps < self.config.first_order_steps;
        let rec = compute_reconstruction(
            &self.mesh,
            self.gas,
            &self.macros,
            &prims,
            self.freestream,
            first_order,
        );
        let (mu_eff, eddy_ratio) = self
            .turbulence
            .effective_viscosities(&self.mesh, self.gas, &prims);
        self.mu_eff = mu_eff;
        self.eddy_ratio = eddy_ratio;

        let mut dt_exp = f64::INFINITY;
        let mut taus_mol = Vec::with_capacity(n);
        let mut will_spawn = false;
        for (i, &p) in prims.iter().enumerate() {
            // Kinetic particle free-flight fraction depends on molecular collision time, not eddy viscosity.
            let tau_mol = self.gas.viscosity(p.temperature_tr) / p.pressure.max(1.0e-30);
            taus_mol.push(tau_mol);
            if self.mesh.cell_is_solid[i] {
                continue;
            }
            let h = self.mesh.cell_size(i);
            let a = self.gas.sound_speed(p);
            let spd = (p.velocity[0] * p.velocity[0]
                + p.velocity[1] * p.velocity[1]
                + p.velocity[2] * p.velocity[2])
                .sqrt();
            let visc_spd = 2.0 * self.mu_eff[i] / (p.density * h);
            let ws =
                (spd + a.max(3.0 * (self.gas.gas_constant() * p.temperature_tr).sqrt()) + visc_spd)
                    .max(1.0e-12);
            dt_exp = dt_exp.min(self.config.cfl * h / ws);
        }
        let dt_exp = dt_exp.clamp(1.0e-12, 1.0);
        if self.config.reference_particle_mass > 0.0 {
            for (i, &tau) in taus_mol.iter().enumerate() {
                if !self.mesh.cell_is_solid[i] {
                    let alpha = (-dt_exp / tau.max(1.0e-30)).exp();
                    let m_plus = alpha * self.wave[i][0].max(0.0) * self.mesh.cell_volumes[i];
                    if alpha > 1.0e-6 && m_plus >= self.config.reference_particle_mass {
                        will_spawn = true;
                        break;
                    }
                }
            }
        }
        let use_particles = !self.particles.is_empty() || will_spawn;

        let residual_l2: f64;
        let mut wall_heat_pairs: Vec<(usize, f64)> = Vec::new();
        let mut last_fluxes: Vec<Conserved3D> = Vec::new();
        let mut part_impulse = [0.0_f64; 3];
        let mut part_heat = 0.0_f64;
        let step_dt: f64;

        match self.config.time_mode {
            TimeIntegrationMode::ImplicitDualTimeBdf2 {
                physical_dt,
                inner_iters,
                pseudo_cfl,
                preconditioned,
            } if !use_particles => {
                step_dt = physical_dt;
                let w_n = self.macros.clone();
                let w_nm1 = self.macros_prev.clone();
                let mut last_res = 0.0;
                for _ in 0..inner_iters.max(1) {
                    self.apply_ibm_ghosts(body);
                    let cur_prims = recover_prims(&self.macros, self.gas)?;
                    let cur_rec = compute_reconstruction(
                        &self.mesh,
                        self.gas,
                        &self.macros,
                        &cur_prims,
                        self.freestream,
                        first_order,
                    );
                    let flux_dt = dt_exp;
                    let outcome = compute_face_wave_fluxes(
                        &self.mesh,
                        self.gas,
                        flux_dt,
                        &self.macros,
                        &self.macros,
                        &self.mu_eff,
                        &self.eddy_ratio,
                        &cur_rec,
                        self.freestream,
                        body.map(|b| (b, self.time_s)),
                    )?;
                    wall_heat_pairs = outcome.wall_heat_fluxes;
                    last_fluxes = outcome.fluxes;
                    let div = self.face_divergence(&last_fluxes);
                    let dt_pseudo = self.pseudo_timesteps(
                        &cur_prims,
                        pseudo_cfl,
                        preconditioned,
                        Some(physical_dt),
                    );
                    let rhs: Vec<Conserved3D> = (0..n)
                        .into_par_iter()
                        .map(|c| {
                            if self.mesh.cell_is_solid[c] {
                                return [0.0; 6];
                            }
                            let vol = self.mesh.cell_volumes[c];
                            std::array::from_fn(|k| {
                                let unsteady = (1.5 * self.macros[c][k] - 2.0 * w_n[c][k]
                                    + 0.5 * w_nm1[c][k])
                                    * (vol / physical_dt);
                                div[c][k] / flux_dt - unsteady
                            })
                        })
                        .collect();
                    let dq = lusgs_update(
                        &self.mesh,
                        self.gas,
                        &self.macros,
                        &cur_prims,
                        &self.mu_eff,
                        &rhs,
                        ImplicitStep {
                            dt_pseudo: &dt_pseudo,
                            dt_phys: Some(physical_dt),
                            preconditioned,
                        },
                    );
                    last_res = self.apply_safe_increment(&dq)?;
                }
                self.macros_prev = w_n;
                self.wave = self.macros.clone();
                residual_l2 = last_res;
            }
            TimeIntegrationMode::ImplicitSteadyLuSus {
                pseudo_cfl,
                preconditioned,
            } if !use_particles => {
                let flux_dt = dt_exp;
                step_dt = dt_exp;
                let outcome = compute_face_wave_fluxes(
                    &self.mesh,
                    self.gas,
                    flux_dt,
                    &self.macros,
                    &self.macros,
                    &self.mu_eff,
                    &self.eddy_ratio,
                    &rec,
                    self.freestream,
                    body.map(|b| (b, self.time_s)),
                )?;
                wall_heat_pairs = outcome.wall_heat_fluxes;
                last_fluxes = outcome.fluxes;
                let div = self.face_divergence(&last_fluxes);
                let dt_pseudo = self.pseudo_timesteps(&prims, pseudo_cfl, preconditioned, None);
                let rhs: Vec<Conserved3D> = (0..n)
                    .into_par_iter()
                    .map(|c| {
                        if self.mesh.cell_is_solid[c] {
                            [0.0; 6]
                        } else {
                            std::array::from_fn(|k| div[c][k] / flux_dt)
                        }
                    })
                    .collect();
                let dq = lusgs_update(
                    &self.mesh,
                    self.gas,
                    &self.macros,
                    &prims,
                    &self.mu_eff,
                    &rhs,
                    ImplicitStep {
                        dt_pseudo: &dt_pseudo,
                        dt_phys: None,
                        preconditioned,
                    },
                );
                residual_l2 = self.apply_safe_increment(&dq)?;
                self.wave = self.macros.clone();
            }
            _ => {
                // Use 0.5x explicit step size for strict 3D operator-split positivity across 6 faces.
                let dt_split = 0.5 * dt_exp;
                step_dt = dt_split;
                let mut pre_cell = vec![[0.0_f64; 6]; n];
                for p in &self.particles {
                    let pc = p.conservative();
                    for k in 0..6 {
                        pre_cell[p.cell][k] += pc[k];
                    }
                }
                let wave_rem = if self.config.reference_particle_mass > 0.0 {
                    sample_wave_particles_3d(
                        &self.mesh,
                        self.gas,
                        dt_split,
                        self.config.reference_particle_mass,
                        self.config.seed,
                        self.steps,
                        &self.wave,
                        &prims,
                        &taus_mol,
                        &mut self.particles,
                        &mut pre_cell,
                    )?
                } else {
                    self.wave.clone()
                };
                let outcome = compute_face_wave_fluxes(
                    &self.mesh,
                    self.gas,
                    dt_split,
                    &self.macros,
                    &wave_rem,
                    &self.mu_eff,
                    &self.eddy_ratio,
                    &rec,
                    self.freestream,
                    body.map(|b| (b, self.time_s)),
                )?;
                wall_heat_pairs = outcome.wall_heat_fluxes;
                last_fluxes = outcome.fluxes;
                let div_wave = self.face_divergence(&last_fluxes);
                let (post_cell, survivors, imp, q_p) = stream_particles_3d(
                    &self.mesh,
                    self.gas,
                    dt_split,
                    &taus_mol,
                    body.map(|b| (b, self.time_s)),
                    std::mem::take(&mut self.particles),
                );
                self.particles = survivors;
                part_impulse = imp;
                part_heat = q_p;

                let mut surv_cell = vec![[0.0_f64; 6]; n];
                for p in &self.particles {
                    let pc = p.conservative();
                    for k in 0..6 {
                        surv_cell[p.cell][k] += pc[k];
                    }
                }

                let mut sq_diff = 0.0_f64;
                let mut fluid_cnt = 0usize;
                for c in 0..n {
                    if self.mesh.cell_is_solid[c] {
                        continue;
                    }
                    let vol = self.mesh.cell_volumes[c];
                    let old_rho = self.macros[c][0];
                    for k in 0..6 {
                        let d_part = post_cell[c][k] - pre_cell[c][k];
                        self.macros[c][k] += (div_wave[c][k] + d_part) / vol;
                        self.wave[c][k] = self.macros[c][k] - surv_cell[c][k] / vol;
                    }
                    self.macros[c] =
                        self.gas
                            .relax_vibrational_point_implicit(self.macros[c], dt_split, c)?;
                    let _ = self.gas.primitive(self.macros[c], c)?;
                    let dr = (self.macros[c][0] - old_rho) / self.freestream.density.max(1.0e-30);
                    sq_diff += dr * dr;
                    fluid_cnt = fluid_cnt.wrapping_add(1);
                }
                residual_l2 = (sq_diff / fluid_cnt.max(1) as f64).sqrt();
            }
        }

        // Point-implicit 2-T relaxation & SA-neg step for implicit continuum modes too
        if !use_particles {
            for c in 0..n {
                if !self.mesh.cell_is_solid[c] {
                    self.macros[c] =
                        self.gas
                            .relax_vibrational_point_implicit(self.macros[c], step_dt, c)?;
                    self.wave[c] = self.macros[c];
                }
            }
            let updated_prims = recover_prims(&self.macros, self.gas)?;
            self.turbulence.step(
                &self.mesh,
                self.gas,
                &updated_prims,
                &self.macros,
                &rec,
                step_dt,
            );
        }

        self.time_s += step_dt;
        self.steps = self.steps.wrapping_add(1);
        self.last_diag = self.compute_diagnostics(
            residual_l2,
            &wall_heat_pairs,
            &last_fluxes,
            part_impulse,
            part_heat,
            step_dt,
        )?;
        Ok(self.last_diag)
    }
}
