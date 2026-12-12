use serde::{Deserialize, Serialize};

use crate::CfdError;

use super::super::mesh::{FaceBoundary3D, UnstructuredMesh3D};
use super::kinetics::ReactionMechanism;
use super::solver::{RdeDiagnostics, ReactiveDetonationConfig, ReactiveDetonationSolver};
use super::thermo::{MAX_REACTIVE_SPECIES, ReactiveMixture, ReactivePrimitive};

/// Configuration for partitioned dual-domain supersonic inlet–isolator + RDE coupled simulation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CoupledInletRdeConfig {
    /// Isolator duct length in metres.
    pub isolator_length_m: f64,
    /// Combustor length in metres.
    pub combustor_length_m: f64,
    /// Duct height in metres.
    pub channel_height_m: f64,
    /// Isolator axial cells.
    pub nx_isolator: usize,
    /// Combustor axial cells.
    pub nx_combustor: usize,
    /// Transverse cells.
    pub ny_cells: usize,
    /// Number of combustor sub-cycles per outer isolator exchange step.
    pub combustor_subcycles: usize,
    /// Inflow static pressure in Pa.
    pub inlet_pressure_pa: f64,
    /// Inflow static temperature in K.
    pub inlet_temperature_k: f64,
    /// Inflow axial velocity in m/s.
    pub inlet_velocity_x: f64,
    /// Combustor micro-injector plenum total pressure in Pa (higher => stronger backpressure).
    pub plenum_pressure_pa: f64,
    /// Combustor micro-injector plenum temperature in K.
    pub plenum_temperature_k: f64,
    /// Combustor equivalence ratio scale applied to fuel mass fraction (`0..=1.5`).
    pub fuel_equivalence: f64,
    /// Reactive kinetics mechanism used inside combustor domain.
    pub mechanism: ReactionMechanism,
}

/// Partitioned dual-domain coupled solver exchanging fluxes & upstream backpressure waves
/// between the frozen supersonic inlet–isolator domain and the reactive RDE combustor domain.
#[derive(Debug, Clone)]
pub struct CoupledInletRdeSolver {
    config: CoupledInletRdeConfig,
    isolator: ReactiveDetonationSolver,
    combustor: ReactiveDetonationSolver,
    nx_iso: usize,
    nx_comb: usize,
    ny: usize,
    unstarted: bool,
    shock_front_x: f64,
}

impl CoupledInletRdeSolver {
    /// Creates a coupled dual-domain isolator–RDE solver.
    pub fn new(config: CoupledInletRdeConfig, mixture: ReactiveMixture) -> Result<Self, CfdError> {
        let mut y_air = [0.0; MAX_REACTIVE_SPECIES];
        y_air[mixture.oxidizer_index] = 0.233;
        y_air[mixture.num_species - 1] = 0.767;
        let r_air = mixture.specific_gas_constant(&y_air);
        let rho_in = config.inlet_pressure_pa / (r_air * config.inlet_temperature_k);
        let dz = 0.01;

        let iso_mesh = UnstructuredMesh3D::cartesian_box(
            [0.0, 0.0, 0.0],
            [config.isolator_length_m, config.channel_height_m, dz],
            [config.nx_isolator, config.ny_cells, 1],
            [
                FaceBoundary3D::SupersonicInlet {
                    density: rho_in,
                    velocity: [config.inlet_velocity_x, 0.0, 0.0],
                    pressure: config.inlet_pressure_pa,
                },
                FaceBoundary3D::Outflow,
                FaceBoundary3D::AdiabaticWall {
                    velocity: [0.0; 3],
                    accommodation: 1.0,
                },
                FaceBoundary3D::AdiabaticWall {
                    velocity: [0.0; 3],
                    accommodation: 1.0,
                },
                FaceBoundary3D::Symmetry,
                FaceBoundary3D::Symmetry,
            ],
        )?;
        let iso_init = vec![
            ReactivePrimitive {
                density: rho_in,
                velocity: [config.inlet_velocity_x, 0.0, 0.0],
                pressure: config.inlet_pressure_pa,
                temperature_k: config.inlet_temperature_k,
                mass_fractions: y_air,
            };
            iso_mesh.num_cells()
        ];
        let p_in_tot = config.inlet_pressure_pa * 8.0;
        let isolator = ReactiveDetonationSolver::new(
            ReactiveDetonationConfig {
                cfl: 0.35,
                second_order: false,
                mechanism: ReactionMechanism::Frozen,
                injector_mass_fractions: y_air,
                reference_cj_speed_m_s: 1_970.0,
                reference_inlet_pt_pa: p_in_tot,
                isolator_exit_x_m: Some(config.isolator_length_m),
                unstart_pressure_factor: 2.0,
            },
            mixture,
            iso_mesh,
            &iso_init,
        )?;

        let mut y_fuel_mix = [0.0; MAX_REACTIVE_SPECIES];
        let yf = (0.028 * config.fuel_equivalence).clamp(0.0, 0.12);
        let yo = (0.233 * (1.0 - yf)).max(0.1);
        y_fuel_mix[mixture.fuel_index] = yf;
        y_fuel_mix[mixture.oxidizer_index] = yo;
        y_fuel_mix[mixture.num_species - 1] = (1.0 - yf - yo).max(0.0);

        let comb_mesh = UnstructuredMesh3D::cartesian_box(
            [config.isolator_length_m, 0.0, 0.0],
            [
                config.isolator_length_m + config.combustor_length_m,
                config.channel_height_m,
                dz,
            ],
            [config.nx_combustor, config.ny_cells, 1],
            [
                FaceBoundary3D::SupersonicInlet {
                    density: rho_in,
                    velocity: [config.inlet_velocity_x, 0.0, 0.0],
                    pressure: config.inlet_pressure_pa,
                },
                FaceBoundary3D::Outflow,
                FaceBoundary3D::ChokedMicroInjector {
                    plenum_pressure_pa: config.plenum_pressure_pa,
                    plenum_temperature_k: config.plenum_temperature_k,
                    area_ratio: 0.55,
                    injection_species_index: mixture.fuel_index,
                },
                FaceBoundary3D::AdiabaticWall {
                    velocity: [0.0; 3],
                    accommodation: 1.0,
                },
                FaceBoundary3D::Symmetry,
                FaceBoundary3D::Symmetry,
            ],
        )?;
        let mut comb_init = Vec::with_capacity(comb_mesh.num_cells());
        for center in comb_mesh.cell_centers.iter().take(comb_mesh.num_cells()) {
            let x_rel = center[0] - config.isolator_length_m;
            let hot = x_rel < 0.25 * config.combustor_length_m && config.fuel_equivalence > 0.2;
            comb_init.push(ReactivePrimitive {
                density: if hot { rho_in * 1.4 } else { rho_in },
                velocity: [config.inlet_velocity_x * 0.7, 0.0, 0.0],
                pressure: if hot {
                    config.inlet_pressure_pa * 6.5
                } else {
                    config.inlet_pressure_pa * 1.2
                },
                temperature_k: if hot {
                    2_200.0
                } else {
                    config.inlet_temperature_k * 1.3
                },
                mass_fractions: y_fuel_mix,
            });
        }
        let combustor = ReactiveDetonationSolver::new(
            ReactiveDetonationConfig {
                cfl: 0.35,
                second_order: false,
                mechanism: config.mechanism,
                injector_mass_fractions: y_fuel_mix,
                reference_cj_speed_m_s: 1_970.0,
                reference_inlet_pt_pa: p_in_tot,
                isolator_exit_x_m: None,
                unstart_pressure_factor: 2.0,
            },
            mixture,
            comb_mesh,
            &comb_init,
        )?;

        Ok(Self {
            config,
            isolator,
            combustor,
            nx_iso: config.nx_isolator,
            nx_comb: config.nx_combustor,
            ny: config.ny_cells,
            unstarted: false,
            shock_front_x: config.isolator_length_m,
        })
    }

    /// Executes coupled dual-domain stepping with characteristic interface exchange and returns combined diagnostics.
    pub fn step_coupled(&mut self, outer_steps: usize) -> Result<RdeDiagnostics, CfdError> {
        for _ in 0..outer_steps {
            // 1. Sub-cycle combustor domain under current isolator interface inflow
            self.combustor
                .run_steps(self.config.combustor_subcycles.max(1))?;
            // 2. Average combustor headwall pressure -> impose backpressure on isolator exit
            let comb_prims = self.combustor.primitives()?;
            let mut head_p = 0.0;
            for j in 0..self.ny {
                head_p += comb_prims[j * self.nx_comb].pressure;
            }
            head_p /= self.ny as f64;
            for fid in 0..self.isolator.mesh.num_faces() {
                if matches!(
                    self.isolator.mesh.face_boundary[fid],
                    FaceBoundary3D::Outflow | FaceBoundary3D::SubsonicPressureOutlet { .. }
                ) {
                    self.isolator.mesh.face_boundary[fid] =
                        FaceBoundary3D::SubsonicPressureOutlet {
                            back_pressure_pa: head_p,
                        };
                }
            }
            // 3. Advance isolator domain
            self.isolator.step()?;

            // 4. Push isolator exit state to combustor inlet and track upstream shock train
            let iso_prims = self.isolator.primitives()?;
            let mut iface_rho = 0.0;
            let mut iface_u = 0.0;
            let mut iface_p = 0.0;
            for j in 0..self.ny {
                let c_end = j * self.nx_iso + (self.nx_iso - 1);
                iface_rho += iso_prims[c_end].density;
                iface_u += iso_prims[c_end].velocity[0];
                iface_p += iso_prims[c_end].pressure;
            }
            iface_rho /= self.ny as f64;
            iface_u = (iface_u / self.ny as f64).max(50.0);
            iface_p /= self.ny as f64;
            for fid in 0..self.combustor.mesh.num_faces() {
                if matches!(
                    self.combustor.mesh.face_boundary[fid],
                    FaceBoundary3D::SupersonicInlet { .. }
                ) {
                    self.combustor.mesh.face_boundary[fid] = FaceBoundary3D::SupersonicInlet {
                        density: iface_rho,
                        velocity: [iface_u, 0.0, 0.0],
                        pressure: iface_p,
                    };
                }
            }

            // Detect shock-train advance inside isolator
            let p_thresh = self.config.inlet_pressure_pa * 2.5;
            let mut front = self.config.isolator_length_m;
            for (c, p) in iso_prims.iter().enumerate() {
                if p.pressure > p_thresh {
                    front = front.min(self.isolator.mesh.cell_centers[c][0]);
                }
            }
            self.shock_front_x = front;
            if front <= 2.5 * (self.config.isolator_length_m / self.nx_iso as f64) {
                self.unstarted = true;
            }
        }
        let mut diag = self.combustor.diagnostics();
        diag.shock_train_front_x_m = self.shock_front_x;
        diag.inlet_unstarted = self.unstarted;
        Ok(diag)
    }

    /// Borrows the downstream rotating-detonation combustor solver.
    pub fn combustor(&self) -> &ReactiveDetonationSolver {
        &self.combustor
    }

    /// Borrows the upstream supersonic inlet–isolator solver.
    pub fn isolator(&self) -> &ReactiveDetonationSolver {
        &self.isolator
    }
}
