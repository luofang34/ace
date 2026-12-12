//! Unified 3D unstructured / octree AMR implicit turbulent multi-temperature UGKWP solver.

mod flux_3d;
mod implicit;
mod mesh;
mod octree;
mod particles_3d;
pub mod reactive;
mod reconstruct;
mod solver;
mod thermo;
mod turbulence;
mod vtk_3d;

#[cfg(test)]
mod calibration_tests;
#[cfg(test)]
mod hlpw_tests;
#[cfg(test)]
mod multienv_tests;
#[cfg(test)]
mod tests;

pub use mbd_core::GasSpecies;
pub use mesh::{
    AnnularRdeMeshConfig, FaceBoundary3D, IbmGhostCell, InletIsolatorRdeMeshConfig,
    UnstructuredMesh3D, UnwrappedRdeMeshConfig,
};
pub use octree::{
    AmrAdaptReport, BodySdf3D, CylinderZBody3D, FlappingEllipsoid3D, NacaAirfoilSlab3D,
    OctreeAmrConfig, SolutionAmrConfig, SphereBody3D, build_octree_mesh,
    build_octree_mesh_unbounded,
};
pub use reactive::{
    CjDetonationState, CoupledInletRdeConfig, CoupledInletRdeSolver, MAX_REACTIVE_SPECIES,
    RdeDiagnostics, ReactionMechanism, ReactiveConserved, ReactiveDetonationConfig,
    ReactiveDetonationSolver, ReactiveMixture, ReactivePrimitive, compute_cj_detonation,
    write_reactive_vtu,
};
pub use solver::{TimeIntegrationMode, Ugkwp3DConfig, Ugkwp3DDiagnostics, Ugkwp3DSolver};
pub use thermo::{Conserved3D, PlanetaryGas, PlanetaryGasPreset, Primitive3D};
pub use turbulence::{
    TurbulenceModel3D, WallModelConfig, WallModelState, evaluate_equilibrium_wall_model,
};
pub use vtk_3d::{Vtk3DMetadata, write_ugkwp3d_vtu};
