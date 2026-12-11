//! Unified Gas-Kinetic Scheme (UGKS) and Unified Gas-Kinetic Wave-Particle
//! (UGKWP) multiscale solvers for seamless continuum-to-free-molecular flows.

mod boundary_1d;
mod quadrature;
pub(crate) mod shakhov;
mod solver_1d;
mod ugkwp_1d;
mod ugkwp_flux;
mod vtk;

#[cfg(test)]
mod tests;

pub use shakhov::{KineticGas, Macro1D, Primitive1D};
pub use solver_1d::{Boundary1D, Ugks1DConfig, Ugks1DSolver, Ugks1DState};
pub use ugkwp_1d::{Ugkwp1DConfig, Ugkwp1DSolver, UgkwpDiagnostics};
pub use vtk::write_ugks_profile_vtp;
