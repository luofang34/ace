use super::{
    arguments::{Command, CommonArgs, DrawingArgs, OutputArgs},
    output::emit_canonical_blocking,
};
use crate::domain::diagnostic::{AexError, AexResult};
use std::path::PathBuf;

pub(super) fn drawing_blocking(args: DrawingArgs) -> AexResult<()> {
    let result = crate::services::drawing::run_blocking(
        &args.source,
        &args.directory,
        &args.common.override_map(),
        crate::services::drawing::DrawingOptions {
            paper: args.paper,
            plan: args.plan,
            candidate: args.candidate,
            scenario: args.scenario,
            replay: args.replay,
            branding: args.branding,
            drawing_data: args.drawing_data,
            from_snapshot: args.from_snapshot,
        },
    )?;
    emit_canonical_blocking(&result, &args.common.output)
}

pub(super) async fn sheet(scenario: PathBuf, port: u16, common: CommonArgs) -> AexResult<()> {
    let server = crate::services::sheet::start(&scenario, port, &common.override_map()).await?;
    let result = async {
        emit_canonical_blocking(
            &serde_json::json!({"url":format!("http://{}",server.address),"model":scenario}),
            &common.output,
        )?;
        tokio::signal::ctrl_c()
            .await
            .map_err(|source| AexError::Service {
                operation: "wait for sheet shutdown",
                source: Box::new(source),
            })
    }
    .await;
    let shutdown = server.shutdown().await;
    result.and(shutdown)
}

/// Probabilistic, measured-data and fleet-level evaluations of synthesis models.
pub(super) fn system_blocking(command: Command) -> AexResult<()> {
    use crate::services::system;
    match command {
        Command::Uncertainty {
            scenario,
            plan,
            common,
        } => emit_canonical_blocking(
            &system::uncertainty_blocking(&scenario, &plan, &common.override_map())?,
            &common.output,
        ),
        Command::Calibrate {
            scenario,
            case,
            common,
        } => emit_canonical_blocking(
            &system::calibrate_blocking(&scenario, &case, &common.override_map())?,
            &common.output,
        ),
        Command::Campaign { campaign, output } => {
            emit_canonical_blocking(&system::campaign_blocking(&campaign)?, &output)
        }
        _ => Err(AexError::validation(
            "UNSUPPORTED_COMMAND",
            "command",
            "not a system evaluation command",
        )),
    }
}

/// Export a synthesized vehicle into a verified `syspack` directory.
pub(super) fn export_blocking(
    scenario: PathBuf,
    output_dir: PathBuf,
    common: CommonArgs,
) -> AexResult<()> {
    let outcome = crate::services::vehicle_export::export_blocking(
        &scenario,
        &output_dir,
        &common.override_map(),
    )?;
    emit_canonical_blocking(&outcome, &common.output)
}

/// Apply an edit file, ironbird feedback JSON, and `--set` assignments as one revision.
pub(super) fn edit_blocking(command: Command) -> AexResult<()> {
    let Command::Edit {
        scenario,
        edits,
        from_feedback,
        expected_revision,
        save_as,
        common,
    } = command
    else {
        return Err(AexError::validation(
            "UNSUPPORTED_COMMAND",
            "command",
            "not a vehicle edit command",
        ));
    };
    let edits: Vec<ace_model::ModelEdit> = match &edits {
        Some(path) => {
            let content = std::fs::read_to_string(path).map_err(|source| AexError::Read {
                path: path.clone(),
                source,
            })?;
            serde_yaml::from_str(&content).map_err(|source| AexError::Yaml {
                path: path.clone(),
                source,
            })?
        }
        None => Vec::new(),
    };
    let mut updates = match &from_feedback {
        Some(path) => load_feedback_updates(&scenario, path)?,
        None => std::collections::BTreeMap::new(),
    };
    updates.extend(common.override_map());
    let outcome = crate::services::vehicle_edit::edit_blocking(
        &scenario,
        &crate::services::vehicle_edit::VehicleEdit {
            edits: &edits,
            updates: &updates,
            expected_revision,
            save_as: save_as.as_deref(),
        },
    )?;
    emit_canonical_blocking(&outcome, &common.output)
}

#[derive(serde::Deserialize)]
struct FeedbackUpdate {
    parameter: String,
    value: f64,
    unit: String,
}

#[derive(serde::Deserialize)]
struct IronbirdFeedback {
    vehicle_id: String,
    updates: Vec<FeedbackUpdate>,
}

fn load_feedback_updates(
    scenario: &std::path::Path,
    feedback_path: &std::path::Path,
) -> AexResult<std::collections::BTreeMap<String, String>> {
    let file =
        crate::services::vehicle_document::DocumentFile::open_blocking(scenario.to_path_buf())?;
    let bytes = std::fs::read(feedback_path).map_err(|source| AexError::Read {
        path: feedback_path.to_path_buf(),
        source,
    })?;
    let feedback: IronbirdFeedback =
        serde_json::from_slice(&bytes).map_err(|source| AexError::Json { source })?;
    if feedback.vehicle_id != file.model().id {
        return Err(AexError::validation(
            "VEHICLE_ID_MISMATCH",
            "from_feedback",
            format!(
                "feedback vehicle_id `{}` does not match `{}`",
                feedback.vehicle_id,
                file.model().id
            ),
        ));
    }
    Ok(feedback
        .updates
        .into_iter()
        .map(|u| (u.parameter, format!("{} {}", u.value, u.unit)))
        .collect())
}

/// Classify a `FluidProblemSpec` JSON, route across free-software CFD solvers, and optionally bundle or execute.
pub(super) fn cfd_route_blocking(
    problem: PathBuf,
    bundle_dir: Option<PathBuf>,
    run_native: bool,
    output: OutputArgs,
) -> AexResult<()> {
    let bytes = std::fs::read(&problem).map_err(|source| AexError::Read {
        path: problem.clone(),
        source,
    })?;
    let spec: ace_cfd_orchestrator::FluidProblemSpec =
        serde_json::from_slice(&bytes).map_err(|source| AexError::Json { source })?;
    if let Some(dir) = bundle_dir {
        let manifest =
            ace_cfd_orchestrator::execute_or_bundle(&spec, &dir, run_native).map_err(|err| {
                AexError::validation("CFD_ORCHESTRATOR_ERROR", "problem", err.to_string())
            })?;
        return emit_canonical_blocking(&manifest, &output);
    }
    if run_native {
        return Err(AexError::validation(
            "MISSING_BUNDLE_DIR",
            "bundle_dir",
            "--run-native requires --bundle-dir <path>",
        ));
    }
    let solvers = ace_cfd_orchestrator::detect_available_solvers();
    let (regime, routing) =
        ace_cfd_orchestrator::route_problem(&spec, &solvers).map_err(|err| {
            AexError::validation("CFD_ORCHESTRATOR_ERROR", "problem", err.to_string())
        })?;
    emit_canonical_blocking(
        &serde_json::json!({
            "problem": spec.name,
            "regime": regime,
            "routing": routing,
        }),
        &output,
    )
}
