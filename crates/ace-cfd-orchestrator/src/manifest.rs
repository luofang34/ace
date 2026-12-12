//! Unified run manifest and VTK XML/`FieldData` interoperability contract.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{FluidProblemSpec, RegimeClassification, RoutingDecision};

/// Canonical VTK XML and `FieldData` metadata expected from every backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VtkFieldDataContract {
    /// Volumetric / surface VTK file conventions (`.vts`, `.vtu`, `.vtp`).
    pub volume_extension: String,
    /// Surface boundary VTK file extension.
    pub wall_extension: String,
    /// Required `FieldData` metadata keys for automated ParaView (`scivis-paraview`) inspection.
    pub required_field_data_keys: Vec<String>,
}

impl Default for VtkFieldDataContract {
    fn default() -> Self {
        Self {
            volume_extension: "vts|vtu".into(),
            wall_extension: "vtp".into(),
            required_field_data_keys: vec![
                "problem_name".into(),
                "solver_backend".into(),
                "reynolds".into(),
                "mach".into(),
                "knudsen".into(),
                "reference_pressure_pa".into(),
                "reference_temperature_k".into(),
            ],
        }
    }
}

/// Solver-agnostic scalar aerodynamic/aerothermal summary populated on execution.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UnifiedFlowSummary {
    /// True if a live flow solution was computed; false for dry-run case bundle generation.
    pub executed_live: bool,
    /// Solver reported convergence.
    pub converged: bool,
    /// Drag coefficient (`None` when geometry has no force-integration closure in dry-run).
    pub cd: Option<f64>,
    /// Lift coefficient.
    pub cl: Option<f64>,
    /// Stagnation-point heat flux in $\text{W/m}^2$.
    pub stagnation_heat_flux_w_m2: Option<f64>,
    /// Surface-integrated heating rate in W.
    pub integrated_heating_w: Option<f64>,
    /// Peak wall pressure in Pa.
    pub max_wall_pressure_pa: Option<f64>,
    /// Exit-available stagnation pressure gain ratio ($p_{t,\text{out}} / p_{t,\text{in}}$).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eap_gain_ratio: Option<f64>,
    /// Estimated detonation wave propagation speed in m/s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detonation_wave_speed_m_s: Option<f64>,
    /// Fraction of choked micro-injectors instantaneously blocked ($p_{\text{comb}} \ge p_{0,\text{inj}}$).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_injector_fraction: Option<f64>,
    /// True if coupled isolator shock train reached the supersonic inlet lip (unstart).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inlet_unstarted: Option<bool>,
}

/// Serializable manifest describing one classified/routed/executed CFD run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CfdRunManifest {
    /// Schema revision (`1`).
    pub schema_version: u32,
    /// Deterministic SHA-256 run identifier derived from problem spec and routing.
    pub run_id: String,
    /// Validated input problem specification.
    pub problem: FluidProblemSpec,
    /// Dimensionless flow classification.
    pub regime: RegimeClassification,
    /// Chosen primary and cross-check solver routing.
    pub routing: RoutingDecision,
    /// Summary metrics (populated live when executed natively).
    pub summary: UnifiedFlowSummary,
    /// Generated files relative to the output directory (`vtk`, config decks, commands).
    pub artifacts: Vec<String>,
    /// Suggested CLI or container command to launch external backends cleanly.
    pub launch_command: Option<String>,
    /// Unified VTK field-data contract shared across backends.
    pub vtk_field_data_contract: VtkFieldDataContract,
}

pub(crate) fn compute_run_id(
    problem: &FluidProblemSpec,
    routing: &RoutingDecision,
) -> Result<String, serde_json::Error> {
    let mut hasher = Sha256::new();
    hasher.update(serde_json::to_vec(problem)?);
    hasher.update(serde_json::to_vec(routing)?);
    let digest = hex::encode(hasher.finalize());
    Ok(digest.chars().take(16).collect())
}
