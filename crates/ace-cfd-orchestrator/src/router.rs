//! Overlapping free-software backend registry and smooth multi-regime routing.

use serde::{Deserialize, Serialize};
use std::process::Command;

use crate::{FluidProblemSpec, GeometrySpec, OrchestratorError, RegimeClassification, classify};

/// Supported free-software aerodynamic / aerothermal solver backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolverBackendId {
    /// Built-in deterministic axisymmetric Navier-Stokes solver (`crates/ace-cfd`).
    AceCfdNative,
    /// Built-in multiscale continuum-to-free-molecular UGKS/UGKWP kinetic solver (`crates/ace-cfd::ugks`).
    AceUgksNative,
    /// OpenFOAM FVM suite (`simpleFoam`/`pimpleFoam`/`rhoCentralFoam` + optional preCICE FSI).
    OpenFoam,
    /// SU2 / SU2-NEMO compressible & non-equilibrium unstructured RANS/FVM suite.
    Su2,
    /// UQ Eilmer4 compressible & thermochemical non-equilibrium Navier-Stokes solver.
    Eilmer4,
    /// Sandia SPARTA Direct Simulation Monte Carlo (DSMC) rarefied gas solver.
    SpartaDsmc,
}

/// FSF-verified free-software license classification reported for provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SolverLicense {
    /// GNU AGPL-3.0-only (`ace-cfd`).
    Agpl3Only,
    /// GNU GPL-3.0-or-later (`OpenFOAM`).
    Gpl3OrLater,
    /// GNU GPL-3.0 (`Eilmer4`).
    Gpl3,
    /// GNU GPL-2.0-or-later (`SPARTA`).
    Gpl2OrLater,
    /// GNU LGPL-2.1-or-later (`SU2`).
    Lgpl21OrLater,
}

/// FSF free-software hygiene & non-free dependency guard metadata for a solver backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeSoftwareCompliance {
    /// True only when the core backend + required runtime dependencies are FSF-approved Free Software.
    pub fsf_free: bool,
    /// True when results/cases can be orchestrated alongside AGPL-3.0-only workflows (including GPLv3 Sec. 13).
    pub agpl3_compatible_via_gplv3: bool,
    /// Optional upstream third-party components that MUST be excluded (e.g. non-free `ParMETIS`).
    pub forbidden_nonfree_components: Vec<String>,
    /// Mandatory free-build / configuration rules enforced when invoking this backend.
    pub free_build_requirements: Vec<String>,
    /// Free OCI container runtimes preferred over proprietary desktop wrappers.
    pub preferred_oci_runtimes: Vec<String>,
}

/// How the routed solver is executed in the current environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// In-process Rust library execution (`ace-cfd`).
    NativeInProcess,
    /// Host binary available on `$PATH`.
    LocalBinary,
    /// Local binary unavailable; containerized/remote CLI recipe emitted alongside case files.
    ContainerImage,
    /// Deterministic case bundle generated for dry-run inspection or CI verification.
    DryRunCaseBundle,
}

/// Continuous `(Re, M, Kn)` envelope where a solver remains physically accurate.
/// Overlapping envelopes enable smooth dual-solver cross-checks without hard switching.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ValidityBand {
    /// Minimum Reynolds number (`>= 0`).
    pub re_min: f64,
    /// Maximum Reynolds number (`f64::INFINITY` if unbounded).
    pub re_max: f64,
    /// Minimum Mach number.
    pub mach_min: f64,
    /// Maximum Mach number.
    pub mach_max: f64,
    /// Minimum Knudsen number.
    pub kn_min: f64,
    /// Maximum Knudsen number.
    pub kn_max: f64,
    /// Supports coupled structural/FSI simulation (e.g. via preCICE).
    pub supports_fsi: bool,
    /// Supports high-enthalpy non-equilibrium chemistry / multi-species excitation.
    pub supports_non_equilibrium: bool,
    /// Supports axisymmetric `SphereForebody` in-process native solving.
    pub supports_native_sphere: bool,
    /// Supports 1D multiscale `Channel1D` in-process UGKS/UGKWP solving across all Kn.
    pub supports_channel_1d: bool,
    /// Supports general 3D/wing/capsule geometries.
    pub supports_general_geometry: bool,
}

/// Metadata and availability for one registered free-software CFD solver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SolverDescriptor {
    /// Backend identifier.
    pub id: SolverBackendId,
    /// Free-software license.
    pub license: SolverLicense,
    /// Binary command names probed on `$PATH`.
    pub executable_names: Vec<String>,
    /// OCI/Docker image reference for zero-install execution.
    pub container_image: String,
    /// Whether any host executable is currently installed on `$PATH`.
    pub binary_available: bool,
    /// Native availability (always true for `AceCfdNative`).
    pub in_process: bool,
    /// Overlapping physical validity envelope.
    pub validity: ValidityBand,
    /// FSF free-software license & non-free exclusion audit metadata.
    pub compliance: FreeSoftwareCompliance,
}

/// Selected primary and optional cross-check solver for a classified problem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingDecision {
    /// Primary solver selected by overlapping validity and fidelity scoring.
    pub primary: SolverBackendId,
    /// Execution mode available for `primary` (`NativeInProcess` / `LocalBinary` / `ContainerImage` / `DryRunCaseBundle`).
    pub mode: ExecutionMode,
    /// Recommended cross-check solver within an overlapping validity region, if any.
    pub cross_check: Option<SolverBackendId>,
    /// All solvers whose physical [`ValidityBand`] covers this problem (no hard switching).
    pub overlap_backends: Vec<SolverBackendId>,
    /// Human-readable rationale explaining regime metrics and solver choice.
    pub rationale: String,
    /// Free-software build/partitioner guards attached to the selected backends.
    pub compliance_notes: Vec<String>,
}

fn binary_on_path(names: &[&str]) -> bool {
    names.iter().any(|name| {
        Command::new("sh")
            .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
            .status()
            .is_ok_and(|s| s.success())
    })
}

fn free_oci_runtimes() -> Vec<String> {
    vec!["podman".into(), "apptainer".into(), "lima".into()]
}

/// Probes host availability and returns descriptors for all 6 free-software CFD backends.
pub fn detect_available_solvers() -> Vec<SolverDescriptor> {
    vec![
        SolverDescriptor {
            id: SolverBackendId::AceCfdNative,
            license: SolverLicense::Agpl3Only,
            executable_names: vec!["aex".into()],
            container_image: "local/ace-rs:latest".into(),
            binary_available: true,
            in_process: true,
            validity: ValidityBand {
                re_min: 1.0e2,
                re_max: 2.0e6,
                mach_min: 1.2,
                mach_max: 25.0,
                kn_min: 0.0,
                kn_max: 1.0e-2,
                supports_fsi: false,
                supports_non_equilibrium: false,
                supports_native_sphere: true,
                supports_channel_1d: false,
                supports_general_geometry: false,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: Vec::new(),
                free_build_requirements: vec![
                    "Verified by crates/ace-cfd/benchmarks/dependency_guard.py".into(),
                ],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::AceUgksNative,
            license: SolverLicense::Agpl3Only,
            executable_names: vec!["aex".into()],
            container_image: "local/ace-rs:latest".into(),
            binary_available: true,
            in_process: true,
            validity: ValidityBand {
                re_min: 0.0,
                re_max: 1.0e9,
                mach_min: 0.0,
                mach_max: 30.0,
                kn_min: 0.0,
                kn_max: f64::INFINITY,
                supports_fsi: false,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: true,
                supports_general_geometry: false,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: Vec::new(),
                free_build_requirements: vec![
                    "Pure-Rust AGPL-3.0 1D/3D Octree UGKWP multiscale kernel with mbd-core planetary chemistry".into(),
                ],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::OpenFoam,
            license: SolverLicense::Gpl3OrLater,
            executable_names: vec![
                "simpleFoam".into(),
                "pimpleFoam".into(),
                "rhoCentralFoam".into(),
            ],
            container_image: "opencfd/openfoam-default:2406".into(),
            binary_available: binary_on_path(&["simpleFoam", "pimpleFoam", "rhoCentralFoam"]),
            in_process: false,
            validity: ValidityBand {
                re_min: 1.0,
                re_max: 1.0e9,
                mach_min: 0.0,
                mach_max: 6.0,
                kn_min: 0.0,
                kn_max: 1.0e-2,
                supports_fsi: true,
                supports_non_equilibrium: false,
                supports_native_sphere: false,
                supports_channel_1d: false,
                supports_general_geometry: true,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: vec![
                    "ParMETIS (optional non-free partitioner)".into(),
                ],
                free_build_requirements: vec![
                    "Use Scotch (CeCILL-C) or KaHIP (MIT) mesh decomposition".into(),
                ],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::Su2,
            license: SolverLicense::Lgpl21OrLater,
            executable_names: vec!["SU2_CFD".into()],
            container_image: "su2code/su2:8.1.0".into(),
            binary_available: binary_on_path(&["SU2_CFD"]),
            in_process: false,
            validity: ValidityBand {
                re_min: 1.0e2,
                re_max: 1.0e9,
                mach_min: 0.02,
                mach_max: 25.0,
                kn_min: 0.0,
                kn_max: 1.0e-2,
                supports_fsi: true,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: false,
                supports_general_geometry: true,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: vec![
                    "ParMETIS (University of Minnesota non-free)".into(),
                ],
                free_build_requirements: vec![
                    "Disable externals/parmetis; use METIS (Apache-2.0) or PT-Scotch (CeCILL-C)"
                        .into(),
                ],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::Eilmer4,
            license: SolverLicense::Gpl3,
            executable_names: vec!["e4shared".into(), "e4-nk-shared".into()],
            container_image: "uqgdtk/eilmer4:latest".into(),
            binary_available: binary_on_path(&["e4shared", "e4-nk-shared"]),
            in_process: false,
            validity: ValidityBand {
                re_min: 1.0e2,
                re_max: 1.0e9,
                mach_min: 0.5,
                mach_max: 40.0,
                kn_min: 0.0,
                kn_max: 1.0e-2,
                supports_fsi: false,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: false,
                supports_general_geometry: true,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: Vec::new(),
                free_build_requirements: vec!["GPL-3.0 UQ GDTk toolchain".into()],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::SpartaDsmc,
            license: SolverLicense::Gpl2OrLater,
            executable_names: vec!["spa_mpi".into(), "sparta".into()],
            container_image: "sandialabs/sparta:latest".into(),
            binary_available: binary_on_path(&["spa_mpi", "sparta"]),
            in_process: false,
            validity: ValidityBand {
                re_min: 0.0,
                re_max: 1.0e5,
                mach_min: 0.0,
                mach_max: 50.0,
                kn_min: 1.0e-3,
                kn_max: f64::INFINITY,
                supports_fsi: false,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: false,
                supports_general_geometry: true,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: Vec::new(),
                free_build_requirements: vec!["GPL-2.0-or-later Sandia SPARTA build".into()],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
    ]
}

fn covers(desc: &SolverDescriptor, spec: &FluidProblemSpec, regime: &RegimeClassification) -> bool {
    let v = desc.validity;
    let m = regime.metrics;
    let in_bounds = m.reynolds >= v.re_min
        && m.reynolds <= v.re_max
        && m.mach >= v.mach_min
        && m.mach <= v.mach_max
        && m.knudsen >= v.kn_min
        && m.knudsen <= v.kn_max;
    if !in_bounds {
        return false;
    }
    if spec.physics.fsi_coupled && !v.supports_fsi {
        return false;
    }
    if spec.physics.non_equilibrium_chemistry && !v.supports_non_equilibrium {
        return false;
    }
    match spec.geometry {
        GeometrySpec::SphereForebody { .. } => {
            v.supports_native_sphere || v.supports_general_geometry
        }
        GeometrySpec::Channel1D { .. } => v.supports_channel_1d,
        GeometrySpec::OctreeBody3D { .. } => v.supports_channel_1d || v.supports_general_geometry,
        _ => v.supports_general_geometry,
    }
}

fn score_backend(
    desc: &SolverDescriptor,
    spec: &FluidProblemSpec,
    regime: &RegimeClassification,
) -> i32 {
    let m = regime.metrics;
    let mut score = 0;
    if desc.in_process {
        score += 40;
    } else if desc.binary_available {
        score += 20;
    }
    match desc.id {
        SolverBackendId::AceCfdNative
            if matches!(spec.geometry, GeometrySpec::SphereForebody { .. })
                && !spec.physics.non_equilibrium_chemistry =>
        {
            score += 60;
        }
        SolverBackendId::AceUgksNative
            if matches!(
                spec.geometry,
                GeometrySpec::Channel1D { .. } | GeometrySpec::OctreeBody3D { .. }
            ) =>
        {
            score += 80;
        }
        SolverBackendId::OpenFoam
            if m.mach < 0.35 || spec.physics.fsi_coupled || m.reynolds < 1.0e4 =>
        {
            score += 55;
        }
        SolverBackendId::Su2
            if (0.25..5.0).contains(&m.mach) || (m.mach >= 5.0 && m.knudsen < 1.0e-3) =>
        {
            score += 55;
        }
        SolverBackendId::Eilmer4 if m.mach >= 5.0 && regime.thermal_non_equilibrium_likely => {
            score += 52;
        }
        SolverBackendId::SpartaDsmc if m.knudsen >= 1.0e-2 || spec.physics.rarefied_dsmc => {
            score += 70;
        }
        _ => score += 10,
    }
    score
}

/// Routes a validated [`FluidProblemSpec`] onto overlapping free-software CFD solvers.
pub fn route_problem(
    spec: &FluidProblemSpec,
    solvers: &[SolverDescriptor],
) -> Result<(RegimeClassification, RoutingDecision), OrchestratorError> {
    let regime = classify(spec)?;
    let mut eligible: Vec<(&SolverDescriptor, i32)> = solvers
        .iter()
        .filter(|d| covers(d, spec, &regime))
        .map(|d| (d, score_backend(d, spec, &regime)))
        .collect();
    if eligible.is_empty() {
        return Err(OrchestratorError::UnsupportedRegime {
            name: spec.name.clone(),
            detail: format!(
                "Re={:.2e}, M={:.3}, Kn={:.2e}, fsi={}, chem={}",
                regime.metrics.reynolds,
                regime.metrics.mach,
                regime.metrics.knudsen,
                spec.physics.fsi_coupled,
                spec.physics.non_equilibrium_chemistry
            ),
        });
    }
    eligible.sort_by_key(|a| std::cmp::Reverse(a.1));
    let primary_desc = eligible
        .first()
        .ok_or_else(|| OrchestratorError::UnsupportedRegime {
            name: spec.name.clone(),
            detail: "empty solver candidate list".into(),
        })?
        .0;
    let overlap_backends: Vec<SolverBackendId> = eligible.iter().map(|(d, _)| d.id).collect();
    let cross_desc = eligible
        .get(1)
        .filter(|(d, _)| d.id != primary_desc.id)
        .map(|(d, _)| *d);
    let cross_check = cross_desc.map(|d| d.id);
    let mut compliance_notes = primary_desc.compliance.free_build_requirements.clone();
    if let Some(cross) = cross_desc {
        compliance_notes.extend(cross.compliance.free_build_requirements.iter().cloned());
    }
    let mode = if primary_desc.in_process {
        ExecutionMode::NativeInProcess
    } else if primary_desc.binary_available {
        ExecutionMode::LocalBinary
    } else {
        ExecutionMode::ContainerImage
    };
    let rationale = format!(
        "class={:?}, Re={:.3e}, M={:.3}, Kn={:.3e}, T0={:.1}K; primary={:?}, overlap={:?}",
        regime.class,
        regime.metrics.reynolds,
        regime.metrics.mach,
        regime.metrics.knudsen,
        regime.metrics.stagnation_temperature_k,
        primary_desc.id,
        overlap_backends
    );
    Ok((
        regime,
        RoutingDecision {
            primary: primary_desc.id,
            mode,
            cross_check,
            overlap_backends,
            rationale,
            compliance_notes,
        },
    ))
}
