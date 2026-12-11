//! Canonical solver-agnostic aerodynamic and aerothermal problem specification.

use serde::{Deserialize, Serialize};

use crate::OrchestratorError;

/// Freestream gas mixture preset shared across solver adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GasCompositionKind {
    /// Earth dry air (`N2`/`O2`/`Ar`/`CO2`, 1.4 cold / Air-5 hot).
    EarthAir,
    /// Earth VLEO atomic-oxygen-rich thermosphere (`O`/`N2`/`O2`).
    EarthVleo,
    /// Martian $\text{CO}_2$-dominated atmosphere (`CO2`/`N2`/`Ar`).
    MarsCo2,
    /// Venusian $\text{CO}_2/\text{N}_2$ atmosphere.
    VenusCo2,
    /// Titan nitrogen/methane atmosphere (`N2`/`CH4`).
    TitanN2Ch4,
    /// Jovian hydrogen-helium mixture (`H2`/`He`).
    JupiterH2He,
}

/// Geometry archetype and reference dimensions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GeometrySpec {
    /// Axisymmetric hemispherical forebody (`ace-cfd` / SU2 / Eilmer4).
    SphereForebody {
        /// Body nose radius in metres.
        radius_m: f64,
        /// Outer shock-standoff domain radius in metres.
        outer_radius_m: f64,
        /// Radial mesh cells for native `ace-cfd`.
        radial_cells: usize,
        /// Angular mesh cells for native `ace-cfd`.
        angular_cells: usize,
        /// Near-wall mesh clustering factor.
        stretching: f64,
    },
    /// 2D or 2.5D lifting wing / airfoil section.
    WingSection {
        /// Reference chord in metres.
        chord_m: f64,
        /// Reference span in metres.
        span_m: f64,
        /// Angle of attack in degrees.
        angle_of_attack_deg: f64,
    },
    /// Complete 3D airframe or launch/entry vehicle.
    FullVehicle {
        /// Characteristic reference length in metres.
        reference_length_m: f64,
        /// Reference aerodynamic area in $\text{m}^2$.
        reference_area_m2: f64,
        /// Angle of attack in degrees.
        angle_of_attack_deg: f64,
    },
    /// Low-Re flapping / articulating wing (e.g. fruit fly / MAV).
    FlappingWing {
        /// Mean wing chord in metres.
        chord_m: f64,
        /// Wing length in metres.
        span_m: f64,
        /// Flapping frequency in Hz.
        frequency_hz: f64,
        /// Peak-to-peak stroke amplitude in degrees.
        stroke_amplitude_deg: f64,
    },
    /// Blunt planetary entry capsule (e.g. Apollo / MSL).
    BluntCapsule {
        /// Base diameter in metres.
        diameter_m: f64,
        /// Nose radius in metres.
        nose_radius_m: f64,
        /// Trim angle of attack in degrees.
        angle_of_attack_deg: f64,
    },
    /// 1D multiscale continuum-to-rarefied channel / shock-tube benchmark (`ace-cfd` UGKS/UGKWP).
    #[serde(rename = "channel_1d")]
    Channel1D {
        /// Channel length in metres.
        length_m: f64,
        /// Uniform spatial cell count (`>= 4`).
        cells: usize,
    },
    /// 3D octree AMR + sharp-interface immersed body (`ace-cfd` 3D UGKWP with `mbd-core`).
    #[serde(rename = "octree_body_3d")]
    OctreeBody3D {
        /// Characteristic body diameter/length in metres.
        reference_length_m: f64,
        /// Maximum 2:1 balanced octree refinement depth (`0..=6`).
        max_level: u8,
        /// Enable Park 2-T Landau-Teller vibrational non-equilibrium.
        two_temperature: bool,
    },
}

impl GeometrySpec {
    /// Characteristic length scale $L_{\text{ref}}$ in metres.
    pub fn characteristic_length_m(&self) -> f64 {
        match *self {
            Self::SphereForebody { radius_m, .. } => 2.0 * radius_m,
            Self::WingSection { chord_m, .. } | Self::FlappingWing { chord_m, .. } => chord_m,
            Self::FullVehicle {
                reference_length_m, ..
            }
            | Self::OctreeBody3D {
                reference_length_m, ..
            } => reference_length_m,
            Self::BluntCapsule { diameter_m, .. } => diameter_m,
            Self::Channel1D { length_m, .. } => length_m,
        }
    }

    /// Characteristic unsteady frequency in Hz, if inherently oscillating.
    pub fn unsteady_frequency_hz(&self) -> Option<f64> {
        match *self {
            Self::FlappingWing { frequency_hz, .. } => Some(frequency_hz),
            _ => None,
        }
    }
}

/// Ambient freestream fluid conditions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FreestreamState {
    /// Speed in m/s.
    pub speed_m_s: f64,
    /// Density in $\text{kg/m}^3$.
    pub density_kg_m3: f64,
    /// Static pressure in Pa.
    pub pressure_pa: f64,
    /// Static temperature in K.
    pub temperature_k: f64,
    /// Dynamic viscosity in $\text{Pa}\cdot\text{s}$.
    pub viscosity_pa_s: f64,
    /// Thermal conductivity in $\text{W}/(\text{m}\cdot\text{K})$.
    pub conductivity_w_m_k: f64,
    /// Specific gas constant in $\text{J}/(\text{kg}\cdot\text{K})$.
    pub gas_constant_j_kg_k: f64,
    /// Frozen ratio of specific heats $\gamma$.
    pub gamma: f64,
    /// Molecular mean free path in metres (optional override; computed if `None`).
    pub mean_free_path_m: Option<f64>,
    /// Gas composition preset.
    pub gas: GasCompositionKind,
}

/// Thermal wall boundary model.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WallThermalBoundary {
    /// Fixed wall temperature in K.
    Isothermal {
        /// Wall temperature in K.
        temperature_k: f64,
    },
    /// Zero normal heat flux wall.
    Adiabatic,
    /// Radiative equilibrium wall ($\epsilon \sigma T_w^4 = q_w$).
    RadiativeEquilibrium {
        /// Surface hemispherical emissivity (`0..=1`).
        emissivity: f64,
    },
}

/// Active physical coupling requirements.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsFlags {
    /// Couple fluid loads/motions with structural deformation (e.g. preCICE).
    pub fsi_coupled: bool,
    /// Model non-equilibrium finite-rate chemistry / radiation (e.g. SU2-NEMO/Eilmer4).
    pub non_equilibrium_chemistry: bool,
    /// Resolve rarefied kinetic / slip effects via DSMC.
    pub rarefied_dsmc: bool,
    /// Transient time-accurate integration.
    pub unsteady: bool,
}

/// Accuracy vs. cost preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FidelityTarget {
    /// Fastest physically valid model (e.g. Euler / coarse RANS / native).
    Screening,
    /// Standard engineering Navier-Stokes / RANS accuracy.
    #[default]
    Standard,
    /// Verification-grade dual-solver cross-checked run.
    Verification,
}

/// Complete solver-agnostic aerodynamic/aerothermal problem specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FluidProblemSpec {
    /// Problem identifier used for artifact naming and manifests.
    pub name: String,
    /// Geometry and reference scale.
    pub geometry: GeometrySpec,
    /// Ambient freestream properties.
    pub freestream: FreestreamState,
    /// Wall thermal boundary condition.
    pub wall: WallThermalBoundary,
    /// Required coupled physics.
    #[serde(default)]
    pub physics: PhysicsFlags,
    /// Requested fidelity tier.
    #[serde(default)]
    pub fidelity: FidelityTarget,
}

impl FluidProblemSpec {
    /// Validates positivity and finiteness of geometry, freestream, and wall fields.
    pub fn validate(&self) -> Result<(), OrchestratorError> {
        if self.name.trim().is_empty() {
            return Err(OrchestratorError::InvalidProblem {
                field: "name",
                detail: "problem name must be non-empty".into(),
            });
        }
        let l_ref = self.geometry.characteristic_length_m();
        if !l_ref.is_finite() || l_ref <= 0.0 {
            return Err(OrchestratorError::InvalidProblem {
                field: "geometry.characteristic_length_m",
                detail: "characteristic length must be finite and positive".into(),
            });
        }
        let f = &self.freestream;
        let positive = [
            ("freestream.speed_m_s", f.speed_m_s),
            ("freestream.density_kg_m3", f.density_kg_m3),
            ("freestream.pressure_pa", f.pressure_pa),
            ("freestream.temperature_k", f.temperature_k),
            ("freestream.viscosity_pa_s", f.viscosity_pa_s),
            ("freestream.conductivity_w_m_k", f.conductivity_w_m_k),
            ("freestream.gas_constant_j_kg_k", f.gas_constant_j_kg_k),
        ];
        for (field, val) in positive {
            if !val.is_finite() || val <= 0.0 {
                return Err(OrchestratorError::InvalidProblem {
                    field,
                    detail: format!("must be finite and positive, got {val}"),
                });
            }
        }
        if !f.gamma.is_finite() || f.gamma <= 1.0 {
            return Err(OrchestratorError::InvalidProblem {
                field: "freestream.gamma",
                detail: "gamma must be > 1".into(),
            });
        }
        Ok(())
    }
}
