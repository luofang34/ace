//! Solver backend case-bundle emitters and native in-process execution.

mod eilmer4;
mod native_ace_cfd;
mod native_ace_ugks;
mod native_rde;
mod openfoam;
mod sparta;
mod su2;

use std::path::Path;

use crate::manifest::compute_run_id;
use crate::{
    CfdRunManifest, ExecutionMode, FluidProblemSpec, OrchestratorError, SolverBackendId,
    UnifiedFlowSummary, VtkFieldDataContract, detect_available_solvers, route_problem,
};

fn write_text_file(path: &Path, content: &str) -> Result<(), OrchestratorError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| OrchestratorError::Io {
            path: parent.display().to_string(),
            source,
        })?;
    }
    std::fs::write(path, content).map_err(|source| OrchestratorError::Io {
        path: path.display().to_string(),
        source,
    })
}

/// Classifies `spec`, routes it across free-software backends, writes case bundles
/// (or runs `ace-cfd` natively when `run_native` is true and routed to `AceCfdNative`),
/// and writes `run_manifest.json` inside `output_dir`.
pub fn execute_or_bundle(
    spec: &FluidProblemSpec,
    output_dir: &Path,
    run_native: bool,
) -> Result<CfdRunManifest, OrchestratorError> {
    let solvers = detect_available_solvers();
    let (regime, mut routing) = route_problem(spec, &solvers)?;
    std::fs::create_dir_all(output_dir).map_err(|source| OrchestratorError::Io {
        path: output_dir.display().to_string(),
        source,
    })?;

    let mut summary = UnifiedFlowSummary::default();
    let mut artifacts = Vec::new();
    let mut launch_command = None;

    match routing.primary {
        SolverBackendId::AceCfdNative if run_native => {
            let (s, files) = native_ace_cfd::run_live(spec, output_dir)?;
            summary = s;
            artifacts.extend(files);
        }
        SolverBackendId::AceCfdNative => {
            routing.mode = ExecutionMode::DryRunCaseBundle;
            let (files, cmd) = native_ace_cfd::write_case_bundle(spec, output_dir)?;
            artifacts.extend(files);
            launch_command = Some(cmd);
        }
        SolverBackendId::AceUgksNative if run_native => {
            let (s, files) = native_ace_ugks::run_live(spec, &regime, output_dir)?;
            summary = s;
            artifacts.extend(files);
        }
        SolverBackendId::AceUgksNative => {
            routing.mode = ExecutionMode::DryRunCaseBundle;
            let (files, cmd) = native_ace_ugks::write_case_bundle(spec, output_dir)?;
            artifacts.extend(files);
            launch_command = Some(cmd);
        }
        SolverBackendId::Su2 => {
            let (files, cmd) = su2::write_case_bundle(spec, &regime, output_dir)?;
            artifacts.extend(files);
            launch_command = Some(cmd);
        }
        SolverBackendId::OpenFoam => {
            let (files, cmd) = openfoam::write_case_bundle(spec, &regime, output_dir)?;
            artifacts.extend(files);
            launch_command = Some(cmd);
        }
        SolverBackendId::Eilmer4 => {
            let (files, cmd) = eilmer4::write_case_bundle(spec, &regime, output_dir)?;
            artifacts.extend(files);
            launch_command = Some(cmd);
        }
        SolverBackendId::SpartaDsmc => {
            let (files, cmd) = sparta::write_case_bundle(spec, &regime, output_dir)?;
            artifacts.extend(files);
            launch_command = Some(cmd);
        }
    }

    if let Some(cross) = routing.cross_check {
        let cross_dir = output_dir.join("cross_check");
        let cross_files = match cross {
            SolverBackendId::Su2 => su2::write_case_bundle(spec, &regime, &cross_dir)?.0,
            SolverBackendId::OpenFoam => openfoam::write_case_bundle(spec, &regime, &cross_dir)?.0,
            SolverBackendId::Eilmer4 => eilmer4::write_case_bundle(spec, &regime, &cross_dir)?.0,
            SolverBackendId::SpartaDsmc => sparta::write_case_bundle(spec, &regime, &cross_dir)?.0,
            SolverBackendId::AceCfdNative => native_ace_cfd::write_case_bundle(spec, &cross_dir)?.0,
            SolverBackendId::AceUgksNative => {
                native_ace_ugks::write_case_bundle(spec, &cross_dir)?.0
            }
        };
        artifacts.extend(cross_files.into_iter().map(|f| format!("cross_check/{f}")));
    }

    artifacts.push("run_manifest.json".into());
    let run_id = compute_run_id(spec, &routing)?;
    let manifest = CfdRunManifest {
        schema_version: 1,
        run_id,
        problem: spec.clone(),
        regime,
        routing,
        summary,
        artifacts,
        launch_command,
        vtk_field_data_contract: VtkFieldDataContract::default(),
    };
    let json = serde_json::to_string_pretty(&manifest)?;
    write_text_file(&output_dir.join("run_manifest.json"), &json)?;
    Ok(manifest)
}
