//! Unified free-software multi-regime CFD orchestration across continuum,
//! incompressible/flapping FSI, transonic, hypersonic reentry, and rarefied
//! orbital flows without hard switching between solver ecosystems.

mod adapters;
mod error;
mod manifest;
mod problem;
mod regime;
mod router;

#[cfg(test)]
mod tests;

pub use adapters::execute_or_bundle;
pub use error::OrchestratorError;
pub use manifest::{CfdRunManifest, UnifiedFlowSummary, VtkFieldDataContract};
pub use problem::{
    DetonationFuel, DetonationSpec, FidelityTarget, FluidProblemSpec, FreestreamState,
    GasCompositionKind, GeometrySpec, PhysicsFlags, WallThermalBoundary,
};
pub use regime::{FlowRegimeClass, RegimeClassification, RegimeMetrics, classify};
pub use router::{
    ExecutionMode, FreeSoftwareCompliance, RoutingDecision, SolverBackendId, SolverDescriptor,
    SolverLicense, ValidityBand, detect_available_solvers, route_problem,
};
