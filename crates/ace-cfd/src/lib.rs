//! Conservative finite-volume kernels for reproducible aerothermal experiments.

mod error;
mod flux;
mod gas;
mod mesh;
mod operator;
mod solver;
pub mod ugks;
pub mod ugkwp3d;
mod vector;
mod vtk;

pub use error::CfdError;
pub use flux::Convection;
pub use gas::{Conserved, GasModel, IdealGas, Primitive};
pub use mesh::{Mesh, SphereGrid};
pub use operator::{
    CellDiagnostic, EnergyBalance, FaceDiagnostic, FlowOperator, Outflow, WallSample,
};
pub use solver::{
    ConvergenceSample, ExplicitSspRk2, ObservationError, Solution, SolverConfig, SteadyIntegrator,
    solve, solve_checkpointed, solve_observed,
};
pub use ugks::{
    Boundary1D, KineticGas, Macro1D, Primitive1D, Ugks1DConfig, Ugks1DSolver, Ugks1DState,
    Ugkwp1DConfig, Ugkwp1DSolver, UgkwpDiagnostics, write_ugks_profile_vtp,
};
pub use vtk::{VtkError, write_field_vts, write_pvd_series, write_wall_vtp};
