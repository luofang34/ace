//! Typed errors for multi-regime CFD classification, routing, and execution.

use thiserror::Error;

/// Failure returned by problem validation, routing, or backend execution.
#[derive(Debug, Error)]
pub enum OrchestratorError {
    /// Problem definition failed physical or geometric validation.
    #[error("invalid CFD problem `{field}`: {detail}")]
    InvalidProblem {
        /// Offending field path.
        field: &'static str,
        /// Validation failure reason.
        detail: String,
    },
    /// No configured free-software backend covers the requested regime and physics.
    #[error("no solver backend satisfies problem `{name}`: {detail}")]
    UnsupportedRegime {
        /// Problem identifier.
        name: String,
        /// Why available backends could not accept the problem.
        detail: String,
    },
    /// Native `ace-cfd` solver execution failed.
    #[error("native ace-cfd execution failed: {0}")]
    NativeCfd(#[from] ace_cfd::CfdError),
    /// Native VTK artifact writing failed.
    #[error("VTK export failed: {0}")]
    Vtk(#[from] ace_cfd::VtkError),
    /// Filesystem I/O failed while writing a solver case bundle or manifest.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Target path.
        path: String,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
    /// JSON serialization failed.
    #[error("JSON serialization failed: {0}")]
    Json(#[from] serde_json::Error),
}
