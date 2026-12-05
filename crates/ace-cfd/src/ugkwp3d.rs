//! Unified 3D unstructured / octree AMR implicit turbulent multi-temperature UGKWP solver.

mod flux_3d;
mod implicit;
mod mesh;
mod octree;
mod particles_3d;
mod reconstruct;
mod solver;
mod thermo;
mod turbulence;
mod vtk_3d;

#[cfg(test)]
mod calibration_tests;
#[cfg(test)]
mod multienv_tests;
#[cfg(test)]
mod tests;

pub use mesh::{FaceBoundary3D, IbmGhostCell, UnstructuredMesh3D};
pub use octree::{
    BodySdf3D, CylinderZBody3D, FlappingEllipsoid3D, NacaAirfoilSlab3D, OctreeAmrConfig,
    SphereBody3D, build_octree_mesh,
};
pub use solver::{TimeIntegrationMode, Ugkwp3DConfig, Ugkwp3DDiagnostics, Ugkwp3DSolver};
pub use thermo::{Conserved3D, PlanetaryGas, PlanetaryGasPreset, Primitive3D};
pub use vtk_3d::{Vtk3DMetadata, write_ugkwp3d_vtu};
