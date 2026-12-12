//! Multi-species compressible reacting-flow, finite-rate detonation, and
//! coupled supersonic inlet–isolator–RDE solver kernels.

mod amr;
mod coupled;
mod flux;
mod kinetics;
mod solver;
mod solver_ops;
mod thermo;
mod vtk;

#[cfg(test)]
mod tests;

pub use coupled::{CoupledInletRdeConfig, CoupledInletRdeSolver};
pub use kinetics::ReactionMechanism;
pub use solver::{RdeDiagnostics, ReactiveDetonationConfig, ReactiveDetonationSolver};
pub use thermo::{
    CjDetonationState, MAX_REACTIVE_SPECIES, ReactiveConserved, ReactiveMixture, ReactivePrimitive,
    compute_cj_detonation,
};
pub use vtk::write_reactive_vtu;
