//! Charts drawn from a synthesized vehicle's own calculation evidence.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ace_engine::{RunRecord, ValueStatus};
use serde::Serialize;

use crate::charts::generators::{constraints, vehicle_payload_range};
use crate::charts::renderer::render_svg_blocking;
use crate::charts::spec::ChartSpec;
use crate::domain::diagnostic::{AexError, AexResult};
use crate::domain::result::ConstraintResult;
use crate::services::vehicle_payload_range::PayloadRange;

/// Plugins whose run details carry enough evidence to draw a chart.
const CHARTED_PLUGINS: [&str; 2] = ["aircraft.constraint_diagram", "aircraft.constraint_sizing"];

/// Chart data for one analysis run and the SVG written from it, when requested.
#[derive(Debug, Serialize)]
pub(crate) struct AnalysisChart {
    pub analysis: String,
    pub plugin: String,
    pub run_id: String,
    pub spec: ChartSpec,
    pub artifact_path: Option<PathBuf>,
}

/// Payload-range corners, optionally with their chart; corner fields stay at the top level.
#[derive(Debug, Serialize)]
pub(crate) struct PayloadRangeOutput {
    #[serde(flatten)]
    pub result: PayloadRange,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chart: Option<PayloadRangeChart>,
}

#[derive(Debug, Serialize)]
pub(crate) struct PayloadRangeChart {
    pub spec: ChartSpec,
    pub artifact_path: PathBuf,
}

/// Synthesize the vehicle and chart the latest run of `analysis` from its recorded details.
pub(crate) fn analysis_blocking(
    path: &Path,
    overrides: &BTreeMap<String, String>,
    analysis: &str,
    artifact: Option<&Path>,
) -> AexResult<AnalysisChart> {
    let mut session = super::synthesis::open_blocking(path, overrides)?;
    if !session.model().analyses.contains_key(analysis) {
        return Err(AexError::validation(
            "UNKNOWN_ANALYSIS",
            analysis.to_owned(),
            "the vehicle declares no analysis with this identifier",
        ));
    }
    let snapshot = session.run()?;
    let node = format!("analysis:{analysis}");
    let run = snapshot
        .runs
        .iter()
        .rev()
        .find(|run| run.node == node)
        .ok_or_else(|| {
            AexError::analysis(
                "ANALYSIS_NOT_RUN",
                format!("{analysis} produced no run record"),
            )
        })?;
    if !matches!(run.status, ValueStatus::Computed | ValueStatus::Approximate) {
        return Err(AexError::analysis(
            "ANALYSIS_FAILED",
            format!(
                "{analysis} did not compute: {}",
                run.message.as_deref().unwrap_or("no diagnostic")
            ),
        ));
    }
    let plugin = plugin_id(run);
    let spec = run_chart(&session.model().name, analysis, run)?.ok_or_else(|| {
        AexError::validation(
            "UNSUPPORTED_ANALYSIS_CHART",
            analysis.to_owned(),
            format!(
                "{plugin} has no chart; charted plugins: {}",
                CHARTED_PLUGINS.join(", ")
            ),
        )
    })?;
    if let Some(artifact) = artifact {
        render_svg_blocking(&spec, artifact)?;
    }
    Ok(AnalysisChart {
        analysis: analysis.to_owned(),
        plugin,
        run_id: run.id.clone(),
        spec,
        artifact_path: artifact.map(Path::to_path_buf),
    })
}

fn plugin_id(run: &RunRecord) -> String {
    run.plugin
        .as_ref()
        .map(|identity| identity.id.clone())
        .unwrap_or_default()
}

/// The chart drawn from one run's recorded details, or `None` for a plugin without one.
pub(crate) fn run_chart(
    name: &str,
    analysis: &str,
    run: &RunRecord,
) -> AexResult<Option<ChartSpec>> {
    match plugin_id(run).as_str() {
        "aircraft.constraint_diagram" => {
            let diagram: ConstraintResult = serde_json::from_value(run.details["diagram"].clone())
                .map_err(|source| {
                    AexError::analysis(
                        "INVALID_ANALYSIS_EVIDENCE",
                        format!("{analysis} details are not a constraint diagram: {source}"),
                    )
                })?;
            Ok(Some(constraints(name, &diagram)))
        }
        "aircraft.constraint_sizing" => {
            let diagram: ConstraintResult = serde_json::from_value(run.details["diagram"].clone())
                .map_err(|source| {
                    AexError::analysis(
                        "INVALID_ANALYSIS_EVIDENCE",
                        format!("{analysis} details are not a constraint diagram: {source}"),
                    )
                })?;
            let mut spec = constraints(name, &diagram);
            if diagram.stall_wing_loading_limit_n_m2.is_finite()
                && let (Some(&x_min), Some(&x_max)) = (spec.x.values.first(), spec.x.values.last())
                && diagram.stall_wing_loading_limit_n_m2 >= x_min
                && diagram.stall_wing_loading_limit_n_m2 <= x_max
            {
                spec.annotations.push(crate::charts::spec::Annotation {
                    x: diagram.stall_wing_loading_limit_n_m2,
                    y: diagram.selected_loading,
                    label: "landing limit".to_owned(),
                });
            }
            Ok(Some(spec))
        }
        _ => Ok(None),
    }
}

/// Attach and render the payload-range chart when an artifact path is given.
pub(crate) fn payload_range_blocking(
    result: PayloadRange,
    artifact: Option<&Path>,
) -> AexResult<PayloadRangeOutput> {
    let chart = match artifact {
        Some(artifact) => {
            let spec = vehicle_payload_range(&result);
            render_svg_blocking(&spec, artifact)?;
            Some(PayloadRangeChart {
                spec,
                artifact_path: artifact.to_path_buf(),
            })
        }
        None => None,
    };
    Ok(PayloadRangeOutput { result, chart })
}

#[cfg(test)]
mod tests;
