use serde::{Deserialize, Serialize};

use crate::CfdError;

use super::super::mesh::{FaceBoundary3D, UnstructuredMesh3D};
use super::flux::{
    ReactiveFaceOutput, boundary_reactive_flux, hllc_multi_species_flux, interior_diffusive_flux,
    stagnation_pressure,
};
use super::kinetics::{ReactionMechanism, compute_rates_and_qdot, step_chemistry_cell};
use super::solver_ops::{blend_midpoint, enforce_positivity, muscl_reconstruct};
use super::thermo::{MAX_REACTIVE_SPECIES, ReactiveConserved, ReactiveMixture, ReactivePrimitive};

/// Configuration for [`ReactiveDetonationSolver`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReactiveDetonationConfig {
    /// Acoustic/convective CFL number (`<= 0.45` recommended for SSP-RK2).
    pub cfl: f64,
    /// Enable second-order MUSCL slope-limited reconstruction.
    pub second_order: bool,
    /// Chemical kinetics mechanism.
    pub mechanism: ReactionMechanism,
    /// Inflow/injector reactant mass fractions.
    pub injector_mass_fractions: [f64; MAX_REACTIVE_SPECIES],
    /// Reference CJ wave speed for normalized $D / D_{\text{CJ}}$ reporting in m/s (`> 0`).
    pub reference_cj_speed_m_s: f64,
    /// Freestream inflow stagnation pressure for Kaemming–Paxson EAP ratio in Pa.
    pub reference_inlet_pt_pa: f64,
    /// Isolator-to-combustor axial boundary coordinate in metres (`None` => no isolator scan).
    pub isolator_exit_x_m: Option<f64>,
    /// Upstream pressure threshold factor relative to initial inflow indicating shock-train presence.
    pub unstart_pressure_factor: f64,
}

/// Quantitative rotating-detonation and isolator-unstart step diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RdeDiagnostics {
    /// Physical simulation time in seconds.
    pub time_s: f64,
    /// Total completed SSP-RK2 time steps.
    pub steps: usize,
    /// Peak instantaneous static pressure in the domain in Pa.
    pub max_pressure_pa: f64,
    /// Peak instantaneous gas temperature in K.
    pub max_temperature_k: f64,
    /// Peak volumetric chemical heat release rate in $\text{W/m}^3$.
    pub peak_heat_release_w_m3: f64,
    /// Tracked detonation wave propagation speed in m/s.
    pub detonation_wave_speed_m_s: f64,
    /// Ratio of tracked detonation wave speed to theoretical $D_{\text{CJ}}$.
    pub cj_speed_ratio: f64,
    /// Kaemming–Paxson Equivalent Available Pressure (mass-flux-averaged $p_t$) at outlet in Pa.
    pub eap_pa: f64,
    /// Ratio of exit EAP to reference inlet total pressure (`> 1.0` indicates pressure gain).
    pub eap_gain_ratio: f64,
    /// Integrated axial thrust force acting on internal RDE chamber walls + momentum flux in N.
    pub net_thrust_n: f64,
    /// Effective propellant specific impulse in seconds.
    pub effective_isp_s: f64,
    /// Fraction of micro-injector faces currently pressure-blocked ($p_c \ge p_{0,\text{inj}}$).
    pub blocked_injector_fraction: f64,
    /// Peak convective heat flux on cooled walls in $\text{W/m}^2$.
    pub peak_wall_heat_flux_w_m2: f64,
    /// Upstream-most position of elevated pressure / shock train inside isolator in m.
    pub shock_train_front_x_m: f64,
    /// True if shock train / high pressure reached the supersonic inlet entrance.
    pub inlet_unstarted: bool,
    /// Maximum species-sum conservation deviation $|\sum \rho Y_k - \rho| / \rho$.
    pub max_species_balance_err: f64,
}

/// Multi-species Strang-split SSP-RK2 compressible reacting-flow and RDE solver.
#[derive(Debug, Clone)]
pub struct ReactiveDetonationSolver {
    pub(crate) config: ReactiveDetonationConfig,
    pub(crate) mixture: ReactiveMixture,
    pub(crate) mesh: UnstructuredMesh3D,
    pub(crate) state: Vec<ReactiveConserved>,
    pub(crate) heat_release: Vec<f64>,
    pub(crate) time_s: f64,
    pub(crate) steps: usize,
    pub(crate) last_peak_x: Option<f64>,
    pub(crate) wave_speed_est: f64,
    pub(crate) last_diag: RdeDiagnostics,
}

impl ReactiveDetonationSolver {
    /// Builds a reactive detonation solver initialized from per-cell primitive states.
    pub fn new(
        config: ReactiveDetonationConfig,
        mixture: ReactiveMixture,
        mesh: UnstructuredMesh3D,
        initial: &[ReactivePrimitive],
    ) -> Result<Self, CfdError> {
        if initial.len() != mesh.num_cells() {
            return Err(CfdError::Configuration(
                "initial reactive state count must match mesh.num_cells()".into(),
            ));
        }
        if config.cfl <= 0.0 || config.cfl > 0.8 {
            return Err(CfdError::Configuration(
                "reactive solver CFL must lie in (0, 0.8]".into(),
            ));
        }
        let state: Vec<ReactiveConserved> = initial.iter().map(|p| mixture.conserved(p)).collect();
        let n = mesh.num_cells();
        let mut solver = Self {
            config,
            mixture,
            mesh,
            state,
            heat_release: vec![0.0; n],
            time_s: 0.0,
            steps: 0,
            last_peak_x: None,
            wave_speed_est: 0.0,
            last_diag: RdeDiagnostics {
                time_s: 0.0,
                steps: 0,
                max_pressure_pa: 0.0,
                max_temperature_k: 0.0,
                peak_heat_release_w_m3: 0.0,
                detonation_wave_speed_m_s: 0.0,
                cj_speed_ratio: 0.0,
                eap_pa: 0.0,
                eap_gain_ratio: 1.0,
                net_thrust_n: 0.0,
                effective_isp_s: 0.0,
                blocked_injector_fraction: 0.0,
                peak_wall_heat_flux_w_m2: 0.0,
                shock_train_front_x_m: config.isolator_exit_x_m.unwrap_or(0.0),
                inlet_unstarted: false,
                max_species_balance_err: 0.0,
            },
        };
        let (_, prims) = solver.recover_all()?;
        solver.update_diagnostics(&prims, &[], 0.0);
        Ok(solver)
    }

    /// Borrows the underlying mesh.
    pub fn mesh(&self) -> &UnstructuredMesh3D {
        &self.mesh
    }

    /// Borrows the mixture descriptor.
    pub fn mixture(&self) -> &ReactiveMixture {
        &self.mixture
    }

    /// Borrows conservative state vector.
    pub fn state(&self) -> &[ReactiveConserved] {
        &self.state
    }

    /// Borrows per-cell volumetric heat-release rates in $\text{W/m}^3$.
    pub fn heat_release(&self) -> &[f64] {
        &self.heat_release
    }

    /// Returns latest diagnostics snapshot.
    pub fn diagnostics(&self) -> RdeDiagnostics {
        self.last_diag
    }

    /// Returns current primitive fields across all cells.
    pub fn primitives(&self) -> Result<Vec<ReactivePrimitive>, CfdError> {
        let mut out = Vec::with_capacity(self.state.len());
        for (c, s) in self.state.iter().enumerate() {
            out.push(self.mixture.primitive(s, c)?);
        }
        Ok(out)
    }

    /// Advances the reacting flowfield by one CFL-limited Strang-split SSP-RK2 step.
    pub fn step(&mut self) -> Result<RdeDiagnostics, CfdError> {
        let (dt, prims) = self.recover_all()?;
        let n = self.state.len();
        let half_dt = 0.5 * dt;
        // Strang Split Stage 1: Chemistry (dt/2)
        for (c, s) in self.state.iter_mut().enumerate() {
            self.heat_release[c] =
                step_chemistry_cell(self.config.mechanism, &self.mixture, s, half_dt);
        }

        // Hydrodynamics SSP-RK2 Stage 1
        let prims1 = self.primitives()?;
        let (rhs1, _) = self.compute_rhs(&prims1)?;
        let u0 = self.state.clone();
        let mut u1 = self.state.clone();
        for c in 0..n {
            u1[c].add_scaled(&rhs1[c], dt);
            enforce_positivity(&self.mixture, &mut u1[c]);
        }
        self.state = u1;

        // Hydrodynamics SSP-RK2 Stage 2
        let prims2 = self.primitives()?;
        let (rhs2, face_outs) = self.compute_rhs(&prims2)?;
        for c in 0..n {
            let next = blend_midpoint(
                &u0[c],
                &self.state[c],
                &rhs2[c],
                dt,
                self.mixture.num_species,
            );
            let mut next = next;
            enforce_positivity(&self.mixture, &mut next);
            self.state[c] = next;
        }

        // Strang Split Stage 2: Chemistry (dt/2)
        for (c, s) in self.state.iter_mut().enumerate() {
            let qdot = step_chemistry_cell(self.config.mechanism, &self.mixture, s, half_dt);
            self.heat_release[c] = qdot;
        }

        self.time_s += dt;
        self.steps = self.steps.wrapping_add(1);
        let prims_end = self.primitives()?;
        self.update_diagnostics(&prims_end, &face_outs, dt);
        let _ = prims;
        Ok(self.last_diag)
    }

    /// Runs `steps` time-accurate iterations.
    pub fn run_steps(&mut self, steps: usize) -> Result<RdeDiagnostics, CfdError> {
        for _ in 0..steps {
            self.step()?;
        }
        Ok(self.last_diag)
    }

    fn recover_all(&self) -> Result<(f64, Vec<ReactivePrimitive>), CfdError> {
        let mut prims = Vec::with_capacity(self.state.len());
        let mut dt = f64::INFINITY;
        for (c, s) in self.state.iter().enumerate() {
            let p = self.mixture.primitive(s, c)?;
            let a = self.mixture.sound_speed(&p);
            let [dx, dy, dz] = self.mesh.cell_extents(c);
            let inv_dt = (p.velocity[0].abs() + a) / dx
                + (p.velocity[1].abs() + a) / dy
                + (p.velocity[2].abs() + a) / dz;
            let dt_c = self.config.cfl / inv_dt.max(1.0);
            dt = dt.min(dt_c);
            prims.push(p);
        }
        Ok((dt.clamp(1.0e-10, 1.0e-4), prims))
    }

    fn compute_rhs(
        &self,
        prims: &[ReactivePrimitive],
    ) -> Result<(Vec<ReactiveConserved>, Vec<ReactiveFaceOutput>), CfdError> {
        let n_cells = self.mesh.num_cells();
        let n_faces = self.mesh.num_faces();
        let mut rhs = vec![ReactiveConserved::ZERO; n_cells];
        let mut face_outs = vec![
            ReactiveFaceOutput {
                flux: ReactiveConserved::ZERO,
                wall_heat_flux_w_m2: 0.0,
                is_wall: false,
                is_outlet: false,
                is_injector: false,
                injector_blocked: false,
                mass_flow_kg_s: 0.0,
                exit_total_pressure_pa: 0.0,
            };
            n_faces
        ];

        for fid in 0..n_faces {
            let owner = self.mesh.face_owner[fid];
            let area = self.mesh.face_areas[fid];
            let normal = self.mesh.face_normals[fid];
            if let Some(nb) = self.mesh.face_neighbor[fid] {
                let p_l = muscl_reconstruct(
                    &self.mesh,
                    &self.mixture,
                    prims,
                    owner,
                    self.mesh.face_centers[fid],
                    self.config.second_order,
                );
                let p_r = muscl_reconstruct(
                    &self.mesh,
                    &self.mixture,
                    prims,
                    nb,
                    self.mesh.face_centers[fid],
                    self.config.second_order,
                );
                let inv = hllc_multi_species_flux(&self.mixture, &p_l, &p_r, normal);
                let dx = [
                    self.mesh.cell_centers[nb][0] - self.mesh.cell_centers[owner][0],
                    self.mesh.cell_centers[nb][1] - self.mesh.cell_centers[owner][1],
                    self.mesh.cell_centers[nb][2] - self.mesh.cell_centers[owner][2],
                ];
                let dist = (dx[0] * dx[0] + dx[1] * dx[1] + dx[2] * dx[2]).sqrt();
                let diff = interior_diffusive_flux(&self.mixture, &p_l, &p_r, normal, dist, 0.0);
                let mut total = inv;
                total.add_scaled(&diff, 1.0);
                let inv_vo = -area / self.mesh.cell_volumes[owner];
                let inv_vn = area / self.mesh.cell_volumes[nb];
                rhs[owner].add_scaled(&total, inv_vo);
                rhs[nb].add_scaled(&total, inv_vn);
            } else {
                let bc = self.mesh.face_boundary[fid];
                let partner_prim = match bc {
                    FaceBoundary3D::Periodic { partner_face, .. } => {
                        self.mesh.face_owner.get(partner_face).map(|&id| &prims[id])
                    }
                    _ => None,
                };
                let fc = self.mesh.face_centers[fid];
                let cc = self.mesh.cell_centers[owner];
                let d_vec = [fc[0] - cc[0], fc[1] - cc[1], fc[2] - cc[2]];
                let normal_dist =
                    (d_vec[0] * normal[0] + d_vec[1] * normal[1] + d_vec[2] * normal[2])
                        .abs()
                        .max(1.0e-6);
                let fout = boundary_reactive_flux(
                    &self.mixture,
                    &prims[owner],
                    bc,
                    normal,
                    area,
                    normal_dist,
                    &self.config.injector_mass_fractions,
                    partner_prim,
                    0.0,
                );
                let inv_vo = -area / self.mesh.cell_volumes[owner];
                rhs[owner].add_scaled(&fout.flux, inv_vo);
                face_outs[fid] = fout;
            }
        }
        Ok((rhs, face_outs))
    }

    fn update_diagnostics(
        &mut self,
        prims: &[ReactivePrimitive],
        face_outs: &[ReactiveFaceOutput],
        dt: f64,
    ) {
        let mut max_p = 0.0_f64;
        let mut max_t = 0.0_f64;
        let mut peak_q = 0.0_f64;
        let mut peak_x = None;
        let mut max_err = 0.0_f64;

        for (c, p) in prims.iter().enumerate() {
            if p.pressure > max_p {
                max_p = p.pressure;
                peak_x = Some(self.mesh.cell_centers[c][0]);
            }
            max_t = max_t.max(p.temperature_k);
            let (_, qd) = compute_rates_and_qdot(
                self.config.mechanism,
                &self.mixture,
                p.density,
                p.temperature_k,
                &p.mass_fractions,
            );
            peak_q = peak_q.max(qd);
            let sum_sp: f64 = self.state[c]
                .species_rho
                .iter()
                .take(self.mixture.num_species)
                .sum();
            let err = (sum_sp - self.state[c].mass).abs() / self.state[c].mass.max(1.0e-12);
            max_err = max_err.max(err);
        }

        if let (Some(prev), Some(curr)) = (self.last_peak_x, peak_x)
            && dt > 1.0e-12
        {
            let dx = curr - prev;
            if dx > 1.0e-6 {
                let v_inst = dx / dt;
                if v_inst > 200.0 && v_inst < 6_000.0 {
                    self.wave_speed_est = if self.wave_speed_est == 0.0 {
                        v_inst
                    } else {
                        0.85 * self.wave_speed_est + 0.15 * v_inst
                    };
                }
            }
        }
        self.last_peak_x = peak_x;

        let mut inj_total = 0usize;
        let mut inj_blocked = 0usize;
        let mut inj_mdot = 0.0_f64;
        let mut out_mdot = 0.0_f64;
        let mut out_pt_weighted = 0.0_f64;
        let mut peak_qw = 0.0_f64;
        let mut wall_force_y = 0.0_f64;
        let mut exit_mom_flux = 0.0_f64;

        for (fid, fout) in face_outs.iter().enumerate() {
            if fout.is_injector {
                inj_total = inj_total.wrapping_add(1);
                if fout.injector_blocked {
                    inj_blocked = inj_blocked.wrapping_add(1);
                }
                inj_mdot += fout.mass_flow_kg_s;
            }
            if fout.is_outlet && fout.mass_flow_kg_s > 0.0 {
                out_mdot += fout.mass_flow_kg_s;
                out_pt_weighted += fout.mass_flow_kg_s * fout.exit_total_pressure_pa;
                exit_mom_flux += self.mesh.face_areas[fid] * fout.flux.momentum[1];
            }
            if fout.is_wall {
                peak_qw = peak_qw.max(fout.wall_heat_flux_w_m2.abs());
                wall_force_y += self.mesh.face_areas[fid] * fout.flux.momentum[1];
            }
        }
        let blocked_frac = if inj_total > 0 {
            inj_blocked as f64 / inj_total as f64
        } else {
            0.0
        };
        let eap_pa = if out_mdot > 1.0e-9 {
            out_pt_weighted / out_mdot
        } else {
            prims
                .iter()
                .map(|p| stagnation_pressure(&self.mixture, p))
                .fold(0.0, f64::max)
        };
        let eap_gain_ratio = eap_pa / self.config.reference_inlet_pt_pa.max(1.0);
        let net_thrust_n = (exit_mom_flux + wall_force_y.abs()).max(0.0);
        let effective_isp_s = if inj_mdot > 1.0e-9 && net_thrust_n > 0.0 {
            net_thrust_n / (inj_mdot * 9.806_65)
        } else {
            0.0
        };

        let mut shock_front_x = self.config.isolator_exit_x_m.unwrap_or(0.0);
        let mut unstarted = false;
        if let Some(x_iso) = self.config.isolator_exit_x_m {
            let p_thresh =
                self.config.reference_inlet_pt_pa * 0.25 * self.config.unstart_pressure_factor;
            let mut min_x = f64::INFINITY;
            for (c, p) in prims.iter().enumerate() {
                let cx = self.mesh.cell_centers[c][0];
                if cx <= x_iso && p.pressure > p_thresh {
                    shock_front_x = shock_front_x.min(cx);
                }
                min_x = min_x.min(cx);
            }
            if min_x.is_finite() && shock_front_x <= min_x + 2.5 * self.mesh.cell_size(0) {
                unstarted = true;
            }
        }

        self.last_diag = RdeDiagnostics {
            time_s: self.time_s,
            steps: self.steps,
            max_pressure_pa: max_p,
            max_temperature_k: max_t,
            peak_heat_release_w_m3: peak_q,
            detonation_wave_speed_m_s: self.wave_speed_est,
            cj_speed_ratio: self.wave_speed_est / self.config.reference_cj_speed_m_s.max(1.0),
            eap_pa,
            eap_gain_ratio,
            net_thrust_n,
            effective_isp_s,
            blocked_injector_fraction: blocked_frac,
            peak_wall_heat_flux_w_m2: peak_qw,
            shock_train_front_x_m: shock_front_x,
            inlet_unstarted: unstarted,
            max_species_balance_err: max_err,
        };
    }
}
