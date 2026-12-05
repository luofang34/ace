use core::f64::consts::TAU;
use serde::{Deserialize, Serialize};

use super::shakhov::{KineticGas, Macro1D, MultiscaleWeights, Primitive1D};
use super::solver_1d::{Boundary1D, Ugks1DState};
use super::ugkwp_flux::compute_wave_fluxes;
use crate::CfdError;

const MAX_NEW_PARTICLES_PER_CELL: usize = 1024;

/// Configuration for the 1D adaptive Unified Gas-Kinetic Wave-Particle (UGKWP) solver.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ugkwp1DConfig {
    /// Total 1D domain length in metres.
    pub length_m: f64,
    /// Number of uniform spatial cells (`>= 4`).
    pub cells: usize,
    /// Courant number (`0 < cfl <= 0.9`).
    pub cfl: f64,
    /// Reference simulation particle mass in $\text{kg/m}^2$ (area-normalized 1D weight).
    pub reference_particle_mass: f64,
    /// Deterministic PRNG seed for particle sampling & collisions.
    pub seed: u64,
    /// Left domain boundary condition.
    pub left_bc: Boundary1D,
    /// Right domain boundary condition.
    pub right_bc: Boundary1D,
}

/// Summary diagnostics reported alongside [`Ugks1DState`] by [`Ugkwp1DSolver`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct UgkwpDiagnostics {
    /// Physical time in seconds.
    pub time_s: f64,
    /// Completed steps.
    pub steps: usize,
    /// Number of surviving discrete simulation particles at end of step.
    pub active_particles: usize,
    /// Domain-averaged continuous wave mass fraction (`1.0` in pure continuum, `-> 0` in free molecular).
    pub mean_wave_fraction: f64,
    /// Total domain mass in $\text{kg/m}^2$.
    pub total_mass: f64,
    /// Total domain momentum in $\text{kg}/(\text{m}\cdot\text{s})$.
    pub total_momentum: f64,
    /// Total domain energy in $\text{J/m}^2$.
    pub total_energy: f64,
}

#[derive(Debug, Clone, Copy)]
struct Particle1D {
    x: f64,
    u: f64,
    mass: f64,
    e_internal: f64,
    newly_sampled: bool,
}

impl Particle1D {
    fn conservative(self) -> Macro1D {
        [
            self.mass,
            self.mass * self.u,
            self.mass * (0.5 * self.u * self.u + self.e_internal),
        ]
    }
}

/// Deterministic 1D Unified Gas-Kinetic Wave-Particle (UGKWP) multiscale solver.
///
/// Automatically transitions between zero-particle deterministic Gas-Kinetic Navier-Stokes
/// in the continuum limit ($\Delta t \gg \tau$) and adaptive collisionless wave particles
/// in transitional and free-molecular regimes ($\Delta t \lesssim \tau$).
#[derive(Debug, Clone)]
pub struct Ugkwp1DSolver {
    config: Ugkwp1DConfig,
    gas: KineticGas,
    dx: f64,
    macros: Vec<Macro1D>,
    wave: Vec<Macro1D>,
    particles: Vec<Particle1D>,
    rng: u64,
    time_s: f64,
    steps: usize,
}

impl Ugkwp1DSolver {
    /// Initializes a 1D UGKWP solver cleanly with all mass in equilibrium hydrodynamic waves.
    pub fn new(
        config: Ugkwp1DConfig,
        gas: KineticGas,
        initial: &[Primitive1D],
    ) -> Result<Self, CfdError> {
        gas.validate()?;
        if !config.length_m.is_finite()
            || config.length_m <= 0.0
            || config.cells < 4
            || !config.cfl.is_finite()
            || config.cfl <= 0.0
            || config.cfl > 0.9
            || !config.reference_particle_mass.is_finite()
            || config.reference_particle_mass <= 0.0
        {
            return Err(CfdError::Configuration(
                "invalid Ugkwp1DConfig bounds".into(),
            ));
        }
        if initial.len() != config.cells {
            return Err(CfdError::Configuration(
                "initial primitive slice length must match config.cells".into(),
            ));
        }
        let dx = config.length_m / config.cells as f64;
        let mut macros = Vec::with_capacity(config.cells);
        for (i, &prim) in initial.iter().enumerate() {
            if !prim.density.is_finite()
                || prim.density <= 0.0
                || !prim.pressure.is_finite()
                || prim.pressure <= 0.0
                || !prim.velocity.is_finite()
            {
                return Err(CfdError::State {
                    cell: i,
                    density: prim.density,
                    pressure: prim.pressure,
                });
            }
            macros.push(gas.conservative(prim));
        }
        let wave = macros.clone();
        Ok(Self {
            config,
            gas,
            dx,
            macros,
            wave,
            particles: Vec::new(),
            rng: config.seed ^ 0x9E37_79B9_7F4A_7C15,
            time_s: 0.0,
            steps: 0,
        })
    }

    /// Returns the macroscopic flow field and particle diagnostics.
    pub fn snapshot(&self) -> (Ugks1DState, UgkwpDiagnostics) {
        let x_centers = (0..self.config.cells)
            .map(|i| (i as f64 + 0.5) * self.dx)
            .collect();
        let mut total_mass = 0.0;
        let mut total_momentum = 0.0;
        let mut total_energy = 0.0;
        let mut wave_mass = 0.0;
        for (w, wh) in self.macros.iter().zip(self.wave.iter()) {
            total_mass += w[0] * self.dx;
            total_momentum += w[1] * self.dx;
            total_energy += w[2] * self.dx;
            wave_mass += wh[0].max(0.0) * self.dx;
        }
        let mean_wave_fraction = if total_mass > 0.0 {
            (wave_mass / total_mass).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let state = Ugks1DState {
            x_centers,
            macros: self.macros.clone(),
            heat_flux: vec![0.0; self.config.cells],
            time_s: self.time_s,
            steps: self.steps,
        };
        let diag = UgkwpDiagnostics {
            time_s: self.time_s,
            steps: self.steps,
            active_particles: self.particles.len(),
            mean_wave_fraction,
            total_mass,
            total_momentum,
            total_energy,
        };
        (state, diag)
    }

    /// Advances one CFL-limited adaptive wave-particle step.
    pub fn step(&mut self, max_dt: Option<f64>) -> Result<f64, CfdError> {
        let n = self.config.cells;
        let mut prims = Vec::with_capacity(n);
        let mut max_speed = 1.0_f64;
        for (i, &w) in self.macros.iter().enumerate() {
            let p = self.gas.primitive(w, i)?;
            let c_th = (self.gas.gas_constant * self.gas.temperature(p)).sqrt();
            max_speed = max_speed.max(p.velocity.abs() + self.gas.sound_speed(p).max(3.5 * c_th));
            prims.push(p);
        }
        let mut dt = self.config.cfl * self.dx / max_speed;
        if let Some(cap) = max_dt {
            dt = dt.min(cap);
        }
        if !dt.is_finite() || dt <= 0.0 {
            return Err(CfdError::Configuration(
                "non-positive UGKWP time step".into(),
            ));
        }

        let taus: Vec<f64> = prims.iter().map(|&p| self.gas.relaxation_time(p)).collect();
        let mut wave_rem = vec![[0.0_f64; 3]; n];
        let mut pre_particle_cell = vec![[0.0_f64; 3]; n];

        for p in &self.particles {
            let cell = ((p.x / self.dx).floor() as isize).clamp(0, n as isize - 1) as usize;
            let pc = p.conservative();
            for c in 0..3 {
                pre_particle_cell[cell][c] += pc[c];
            }
        }

        for i in 0..n {
            let alpha = (-dt / taus[i].max(1.0e-30)).exp();
            let rho_h = self.wave[i][0].max(0.0);
            let m_plus = alpha * rho_h * self.dx;
            let raw_count = (m_plus / self.config.reference_particle_mass).floor() as usize;
            if raw_count == 0 || alpha <= 1.0e-12 || rho_h <= 1.0e-18 {
                wave_rem[i] =
                    if self.wave[i][0] > 1.0e-18 && self.gas.primitive(self.wave[i], i).is_ok() {
                        self.wave[i]
                    } else {
                        self.gas.conservative(Primitive1D {
                            density: rho_h.max(1.0e-18),
                            velocity: prims[i].velocity,
                            pressure: (rho_h.max(1.0e-18) / prims[i].density) * prims[i].pressure,
                        })
                    };
            } else {
                let count = raw_count.min(MAX_NEW_PARTICLES_PER_CELL);
                let sampled_prim = Primitive1D {
                    density: alpha * rho_h,
                    velocity: prims[i].velocity,
                    pressure: (alpha * rho_h / prims[i].density) * prims[i].pressure,
                };
                let sampled_w = self.gas.conservative(sampled_prim);
                let mw_cell = MultiscaleWeights::compute(dt, taus[i]);
                let rem_fraction = if mw_cell.mt4 > 1.0e-30 {
                    ((mw_cell.mt4 - dt * alpha) / mw_cell.mt4).clamp(0.0, 1.0)
                } else {
                    1.0 - alpha
                };
                let rem_rho = (rem_fraction * rho_h).max(1.0e-18);
                wave_rem[i] = self.gas.conservative(Primitive1D {
                    density: rem_rho,
                    velocity: prims[i].velocity,
                    pressure: (rem_rho / prims[i].density) * prims[i].pressure,
                });
                self.sample_wave_particles(
                    i,
                    count,
                    sampled_prim,
                    sampled_w,
                    &mut pre_particle_cell[i],
                )?;
            }
        }

        let f_wave = compute_wave_fluxes(
            self.gas,
            self.dx,
            dt,
            (self.config.left_bc, self.config.right_bc),
            &self.macros,
            &prims,
            &wave_rem,
        )?;
        let (post_particle_cell, survivors) = self.stream_particles(dt, &taus)?;
        self.particles = survivors;

        let mut surv_cell = vec![[0.0_f64; 3]; n];
        for p in &self.particles {
            let cell = ((p.x / self.dx).floor() as isize).clamp(0, n as isize - 1) as usize;
            let pc = p.conservative();
            for c in 0..3 {
                surv_cell[cell][c] += pc[c];
            }
        }

        for i in 0..n {
            for c in 0..3 {
                let d_wave = (f_wave[i][c] - f_wave[i + 1][c]) / self.dx;
                let d_part = (post_particle_cell[i][c] - pre_particle_cell[i][c]) / self.dx;
                self.macros[i][c] += d_wave + d_part;
                self.wave[i][c] = self.macros[i][c] - surv_cell[i][c] / self.dx;
            }
            let _ = self.gas.primitive(self.macros[i], i)?;
        }

        self.time_s += dt;
        self.steps = self.steps.wrapping_add(1);
        Ok(dt)
    }

    /// Advances until `target_time_s` (bounded by `max_steps`).
    pub fn advance_to(
        &mut self,
        target_time_s: f64,
        max_steps: usize,
    ) -> Result<(Ugks1DState, UgkwpDiagnostics), CfdError> {
        if !target_time_s.is_finite() || target_time_s < self.time_s {
            return Err(CfdError::Configuration("invalid target_time_s".into()));
        }
        for _ in 0..max_steps {
            let rem = target_time_s - self.time_s;
            if rem <= 1.0e-15 {
                break;
            }
            self.step(Some(rem))?;
        }
        Ok(self.snapshot())
    }

    fn next_unit(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        ((z >> 11) as f64) / ((1_u64 << 53) as f64)
    }

    fn next_normal(&mut self) -> f64 {
        let u1 = self.next_unit().max(1.0e-15);
        let u2 = self.next_unit();
        (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
    }

    fn sample_wave_particles(
        &mut self,
        cell: usize,
        count: usize,
        prim: Primitive1D,
        sampled_w: Macro1D,
        pre_cell: &mut Macro1D,
    ) -> Result<(), CfdError> {
        let m_tot = sampled_w[0] * self.dx;
        let mp = m_tot / count as f64;
        let t_loc = self.gas.temperature(prim);
        let sigma_u = (self.gas.gas_constant * t_loc).sqrt();
        let e_int_mean = self.gas.internal_dof() * 0.5 * self.gas.gas_constant * t_loc;

        let mut us = Vec::with_capacity(count);
        let mut u_sum = 0.0;
        for _ in 0..count {
            let u_s = sigma_u * self.next_normal();
            u_sum += u_s;
            us.push(u_s);
        }
        let u_mean = u_sum / count as f64;
        let mut fluct_sq_sum = 0.0;
        for u in &mut us {
            *u -= u_mean;
            fluct_sq_sum += (*u) * (*u);
        }
        let target_energy = sampled_w[2] * self.dx;
        let bulk_ke = 0.5 * m_tot * prim.velocity * prim.velocity;
        let thermal_x = 0.5 * m_tot * self.gas.gas_constant * t_loc;
        let beta = if count >= 2 && fluct_sq_sum > 1.0e-30 {
            ((2.0 * thermal_x / m_tot) / (fluct_sq_sum / count as f64)).sqrt()
        } else {
            0.0
        };
        let mut sum_ke = 0.0;
        for u in &mut us {
            *u = prim.velocity + beta * (*u);
            sum_ke += 0.5 * mp * (*u) * (*u);
        }
        let remaining_e = (target_energy - sum_ke).max(bulk_ke * 0.0 + e_int_mean * m_tot * 0.0);
        let e_int = (remaining_e / m_tot).max(0.0);
        let x0 = cell as f64 * self.dx;
        for u in us {
            let p = Particle1D {
                x: x0 + self.next_unit() * self.dx,
                u,
                mass: mp,
                e_internal: e_int,
                newly_sampled: true,
            };
            let pc = p.conservative();
            for c in 0..3 {
                pre_cell[c] += pc[c];
            }
            self.particles.push(p);
        }
        Ok(())
    }

    fn stream_particles(
        &mut self,
        dt: f64,
        taus: &[f64],
    ) -> Result<(Vec<Macro1D>, Vec<Particle1D>), CfdError> {
        let n = self.config.cells;
        let len = self.config.length_m;
        let mut post_cell = vec![[0.0_f64; 3]; n];
        let mut survivors = Vec::with_capacity(self.particles.len());
        let old_particles = std::mem::take(&mut self.particles);

        for mut p in old_particles {
            let cell0 = ((p.x / self.dx).floor() as isize).clamp(0, n as isize - 1) as usize;
            let tf = if p.newly_sampled {
                p.newly_sampled = false;
                dt
            } else {
                let u_rand = self.next_unit().max(1.0e-15);
                (-taus[cell0] * u_rand.ln()).min(dt)
            };
            let survived_collision = tf >= dt - 1.0e-15;
            let mut rem_t = tf;
            let mut in_domain = true;

            for _ in 0..4 {
                if rem_t <= 0.0 || !in_domain {
                    break;
                }
                let x_next = p.x + p.u * rem_t;
                if x_next < 0.0 {
                    let t_hit = if p.u < 0.0 { -p.x / p.u } else { rem_t };
                    rem_t = (rem_t - t_hit).max(0.0);
                    match self.config.left_bc {
                        Boundary1D::Outflow => in_domain = false,
                        Boundary1D::Periodic => p.x = len,
                        Boundary1D::IsothermalWall {
                            temperature_k,
                            velocity_m_s,
                        } => {
                            p.x = 0.0;
                            self.reflect_wall(&mut p, 1.0, temperature_k, velocity_m_s);
                        }
                    }
                } else if x_next >= len {
                    let t_hit = if p.u > 0.0 { (len - p.x) / p.u } else { rem_t };
                    rem_t = (rem_t - t_hit).max(0.0);
                    match self.config.right_bc {
                        Boundary1D::Outflow => in_domain = false,
                        Boundary1D::Periodic => p.x = 0.0,
                        Boundary1D::IsothermalWall {
                            temperature_k,
                            velocity_m_s,
                        } => {
                            p.x = len - 1.0e-12 * len;
                            self.reflect_wall(&mut p, -1.0, temperature_k, velocity_m_s);
                        }
                    }
                } else {
                    p.x = x_next;
                    rem_t = 0.0;
                }
            }
            if in_domain {
                let cell1 = ((p.x / self.dx).floor() as isize).clamp(0, n as isize - 1) as usize;
                let pc = p.conservative();
                for c in 0..3 {
                    post_cell[cell1][c] += pc[c];
                }
                if survived_collision {
                    survivors.push(p);
                }
            }
        }
        Ok((post_cell, survivors))
    }

    fn reflect_wall(&mut self, p: &mut Particle1D, inward_sign: f64, temp_k: f64, u_wall: f64) {
        let u1 = self.next_unit().max(1.0e-15);
        let speed = (-2.0 * self.gas.gas_constant * temp_k * u1.ln()).sqrt();
        p.u = u_wall + inward_sign * speed;
        p.e_internal = self.gas.internal_dof() * 0.5 * self.gas.gas_constant * temp_k;
    }
}
