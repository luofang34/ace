//! End-to-end verification of Raymer Ch. 5 constraint sizing, geometry-coupled
//! supersonic aerodynamics, component weights, and nested 2D (sweep, AR) trade studies.
#![cfg(test)]

use std::error::Error;
use std::fs;
use std::path::PathBuf;

use ace_study::{Feasibility, StopReason, StudyArchive};
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::Value;

fn example_file(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples/supersonic-bizjet")
        .join(name)
}

fn value_metric(report: &Value, parameter: &str) -> Result<f64, Box<dyn Error>> {
    report["snapshot"]["values"][parameter]["quantity"]["value"]
        .as_f64()
        .ok_or_else(|| format!("missing synthesized value for {parameter}").into())
}

#[test]
fn supersonic_bizjet_synthesize_and_cfd_calibration() -> Result<(), Box<dyn Error>> {
    let baseline_out = cargo_bin_cmd!("aex")
        .arg("synthesize")
        .arg(example_file("vehicle.json"))
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .clone();
    let baseline: Value = serde_json::from_slice(&baseline_out.stdout)?;
    assert_eq!(baseline["completed"].as_bool(), Some(true));
    assert_eq!(
        baseline["snapshot"]["closures"]["sizing_loop"]["converged"].as_bool(),
        Some(true)
    );
    let mtow = value_metric(&baseline, "weight.mtow")?;
    let cruise_l_d = value_metric(&baseline, "aero.cruise_l_over_d")?;
    let ws_design = value_metric(&baseline, "sizing.design_wing_loading")?;
    let ws_limit = value_metric(&baseline, "sizing.stall_wing_loading_limit")?;
    let tw_design = value_metric(&baseline, "sizing.design_thrust_to_weight")?;
    let feasible = value_metric(&baseline, "sizing.feasible")?;

    assert!(feasible > 0.5);
    assert!(
        (30_000.0..=75_000.0).contains(&mtow),
        "unexpected baseline MTOW {mtow} kg"
    );
    assert!(
        (6.0..=11.0).contains(&cruise_l_d),
        "unexpected Mach 1.4 cruise L/D {cruise_l_d}"
    );
    assert!(
        (2_000.0..=6_500.0).contains(&ws_design),
        "unexpected design W/S {ws_design} Pa"
    );
    assert!(ws_design <= ws_limit + 1.0e-6);
    assert!(
        (0.25..=0.65).contains(&tw_design),
        "unexpected design T/W {tw_design}"
    );

    // Higher CFD wave-drag calibration offset must raise converged MTOW monotonically.
    let calibrated_out = cargo_bin_cmd!("aex")
        .arg("synthesize")
        .arg(example_file("vehicle.json"))
        .args([
            "--set",
            "aero.cfd_delta_cd_wave=0.004 1",
            "--format",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let calibrated: Value = serde_json::from_slice(&calibrated_out.stdout)?;
    assert_eq!(calibrated["completed"].as_bool(), Some(true));
    let calibrated_mtow = value_metric(&calibrated, "weight.mtow")?;
    assert!(
        calibrated_mtow > mtow + 1_000.0,
        "expected CFD wave-drag increase to raise MTOW ({mtow} -> {calibrated_mtow})"
    );
    Ok(())
}

#[test]
fn constraint_sizing_chart_renders_all_curves_and_corner() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let svg_path = dir.path().join("constraints.svg");
    let out = cargo_bin_cmd!("aex")
        .arg("chart")
        .arg(example_file("vehicle.json"))
        .arg("sizing")
        .arg("--artifact")
        .arg(&svg_path)
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .clone();
    let payload: Value = serde_json::from_slice(&out.stdout)?;
    let series = payload["spec"]["series"]
        .as_array()
        .ok_or("missing chart series")?;
    let ids: Vec<&str> = series
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert!(ids.contains(&"cruise"));
    assert!(ids.contains(&"takeoff"));
    assert!(ids.contains(&"oei_climb"));

    let annotations = payload["spec"]["annotations"]
        .as_array()
        .ok_or("missing chart annotations")?;
    assert!(
        annotations
            .iter()
            .any(|item| item["label"].as_str() == Some("selected design"))
    );
    assert!(
        annotations
            .iter()
            .any(|item| item["label"].as_str() == Some("landing limit"))
    );

    let svg = fs::read_to_string(&svg_path)?;
    assert!(svg.contains("<svg"));
    assert!(svg.contains("selected design"));
    Ok(())
}

#[test]
fn two_dimensional_sweep_aspect_ratio_study_finds_interior_feasible_optimum()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let svg_path = dir.path().join("weight-landscape.svg");
    let out = cargo_bin_cmd!("aex")
        .arg("study")
        .arg(example_file("vehicle.json"))
        .arg("--plan")
        .arg(example_file("trade-study.json"))
        .args(["--chart", "weight.mtow"])
        .arg("--artifact")
        .arg(&svg_path)
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .clone();

    let payload: Value = serde_json::from_slice(&out.stdout)?;
    let candidates = payload["candidates"]
        .as_array()
        .ok_or("missing study candidates")?;
    assert_eq!(candidates.len(), 81);
    assert_eq!(payload["stop_reason"].as_str(), Some("grid_exhausted"));

    let mut feasible_points = Vec::new();
    let mut infeasible_count = 0usize;
    for candidate in candidates {
        let sweep = candidate["updates"]["wing.sweep"]["value"]
            .as_f64()
            .ok_or("missing sweep update")?;
        let ar = candidate["updates"]["wing.aspect_ratio"]["value"]
            .as_f64()
            .ok_or("missing aspect_ratio update")?;
        let mtow = candidate["state"]["values"]["weight.mtow"]["quantity"]["value"]
            .as_f64()
            .ok_or("missing candidate mtow")?;
        let feas = candidate["feasibility"].as_str().unwrap_or("");
        if matches!(feas, "satisfied" | "provisional") {
            feasible_points.push((sweep, ar, mtow));
        } else {
            infeasible_count += 1;
        }
    }

    assert!(
        !feasible_points.is_empty(),
        "grid must contain feasible designs"
    );
    assert!(
        infeasible_count > 0,
        "grid must expose infeasible outside-design-space boundary regions"
    );

    let (best_sweep, best_ar, best_mtow) = feasible_points
        .iter()
        .copied()
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .ok_or("missing feasible optimum")?;
    assert!(
        best_sweep > 28.0 && best_sweep < 60.0,
        "expected interior optimal sweep, got {best_sweep} deg (best MTOW {best_mtow} kg)"
    );
    assert!(
        best_ar > 2.2 && best_ar < 6.2,
        "expected interior optimal aspect ratio, got {best_ar} (best MTOW {best_mtow} kg)"
    );

    let annotations = payload["chart"]["spec"]["annotations"]
        .as_array()
        .ok_or("missing chart optimum annotation")?;
    assert!(annotations.iter().any(|item| {
        item["label"]
            .as_str()
            .is_some_and(|label| label.contains("feasible optimum"))
    }));
    let svg = fs::read_to_string(&svg_path)?;
    assert!(svg.contains("<svg"));
    assert!(svg.contains("feasible optimum"));
    Ok(())
}

#[test]
fn refine_promote_and_drawing_pipeline_succeeds() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let refine_archive_path = dir.path().join("refine-archive.json");
    let promoted_path = dir.path().join("promoted-vehicle.json");
    let drawing_dir = dir.path().join("drawing");

    cargo_bin_cmd!("aex")
        .arg("study")
        .arg(example_file("vehicle.json"))
        .arg("--plan")
        .arg(example_file("refine-study.json"))
        .arg("--output")
        .arg(&refine_archive_path)
        .args(["--format", "json"])
        .assert()
        .success();

    let archive: StudyArchive = serde_json::from_str(&fs::read_to_string(&refine_archive_path)?)?;
    assert!(matches!(
        archive.stop_reason,
        StopReason::RefinementLimit | StopReason::EvaluationBudget
    ));
    let best_id = archive
        .pareto
        .first()
        .or_else(|| archive.provisional_pareto.first())
        .ok_or("missing Pareto optimal candidate")?;
    let best = archive
        .candidates
        .iter()
        .find(|candidate| &candidate.id == best_id)
        .ok_or("missing candidate record")?;
    assert!(matches!(
        best.feasibility,
        Feasibility::Satisfied | Feasibility::Provisional
    ));

    cargo_bin_cmd!("aex")
        .arg("promote")
        .arg(&refine_archive_path)
        .arg(best_id)
        .arg("--save-as")
        .arg(&promoted_path)
        .args(["--format", "json"])
        .assert()
        .success();
    assert!(promoted_path.exists());

    cargo_bin_cmd!("aex")
        .arg("drawing")
        .arg(&promoted_path)
        .arg("--directory")
        .arg(&drawing_dir)
        .args(["--paper", "A3", "--format", "json"])
        .assert()
        .success();
    let entries = fs::read_dir(&drawing_dir)?.count();
    assert!(entries >= 1, "expected orthographic drawing outputs");
    Ok(())
}
