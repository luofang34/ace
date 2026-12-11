//! Verification tests for the Cessna 172S Skyhawk SP N642SP POH vehicle example.
#![cfg(test)]

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::Value;
use std::error::Error;
use std::path::PathBuf;

fn n642sp_vehicle() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/n642sp/vehicle.json")
}

fn value(result: &Value, parameter: &str) -> Result<f64, Box<dyn Error>> {
    result
        .get("snapshot")
        .and_then(|s| s.get("values"))
        .and_then(|v| v.get(parameter))
        .and_then(|p| p.get("quantity"))
        .and_then(|q| q.get("value"))
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("{parameter} quantity value is unavailable").into())
}

#[test]
fn n642sp_synthesizes_with_poh_stall_and_zero_violations() -> Result<(), Box<dyn Error>> {
    let output = cargo_bin_cmd!("aex")
        .arg("synthesize")
        .arg(n642sp_vehicle())
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .clone();
    let result: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(result.get("completed").and_then(Value::as_bool), Some(true));
    let violations = result
        .get("assessment")
        .and_then(|a| a.get("violations"))
        .and_then(Value::as_array)
        .ok_or("missing assessment.violations")?;
    assert!(violations.is_empty(), "violations: {violations:?}");
    let unknown = result
        .get("assessment")
        .and_then(|a| a.get("unknown"))
        .and_then(Value::as_array)
        .ok_or("missing assessment.unknown")?;
    assert!(unknown.is_empty(), "unknown: {unknown:?}");

    let flown_m = value(&result, "mission.flown_distance")?;
    assert!((flown_m - 350.0 * 1852.0).abs() < 1.0, "{flown_m}");
    assert_eq!(
        result
            .get("margins")
            .and_then(|m| m.get("range"))
            .and_then(|r| r.get("status"))
            .and_then(Value::as_str),
        Some("WARN")
    );
    let stall_kt = value(&result, "performance.stall_speed_landing")? / (1852.0 / 3600.0);
    assert!((46.0..=50.0).contains(&stall_kt), "{stall_kt}");
    let remaining_fuel = value(&result, "mission.remaining_fuel")?;
    assert!(remaining_fuel > 50.0, "{remaining_fuel}");
    let installed_ratio = value(&result, "constraints.installed_to_required_loading")?;
    assert!((1.0..=1.2).contains(&installed_ratio), "{installed_ratio}");
    let stall_ratio = value(&result, "constraints.stall_limit_to_selected_wing_loading")?;
    assert!((1.0..=1.2).contains(&stall_ratio), "{stall_ratio}");
    assert_eq!(
        result
            .get("margins")
            .and_then(|m| m.get("cruise_excess_power"))
            .and_then(|c| c.get("status"))
            .and_then(Value::as_str),
        Some("PASS")
    );
    let climb_roc = value(&result, "cruise_point.rate_of_climb")?;
    assert!(climb_roc > 1.5, "{climb_roc}");
    Ok(())
}

#[test]
fn n642sp_payload_range_matches_full_fuel_design_loading() -> Result<(), Box<dyn Error>> {
    let output = cargo_bin_cmd!("aex")
        .arg("payload-range")
        .arg(n642sp_vehicle())
        .args(["--distance", "mission.distance"])
        .args(["--remaining", "mission.remaining_fuel"])
        .args(["--maximum-takeoff-mass", "weight.mtow"])
        .args(["--maximum-payload", "weight.maximum_payload"])
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .clone();
    let result: Value = serde_json::from_slice(&output.stdout)?;
    let points = result
        .get("points")
        .and_then(Value::as_array)
        .ok_or("missing points")?;
    let mut range_by_id = std::collections::BTreeMap::new();
    for point in points {
        let id = point
            .get("id")
            .and_then(Value::as_str)
            .ok_or("missing id")?;
        assert_eq!(
            point
                .get("range")
                .and_then(|r| r.get("unit"))
                .and_then(Value::as_str),
            Some("nmi")
        );
        let range = point
            .get("range")
            .and_then(|r| r.get("value"))
            .and_then(Value::as_f64)
            .ok_or("missing range value")?;
        range_by_id.insert(id, range);
    }
    let design = *range_by_id.get("design").ok_or("missing design")?;
    let payload = *range_by_id
        .get("maximum_payload")
        .ok_or("missing maximum_payload")?;
    let fuel = *range_by_id
        .get("maximum_fuel")
        .ok_or("missing maximum_fuel")?;
    let ferry = *range_by_id.get("ferry").ok_or("missing ferry")?;
    assert_eq!(payload, 0.0);
    assert!((design - fuel).abs() < 1e-6, "{design} vs {fuel}");
    assert!((600.0..=680.0).contains(&design), "{design}");
    assert!(ferry > design && ferry < 800.0, "{ferry} vs {design}");
    Ok(())
}

#[test]
fn n642sp_exports_verified_syspack() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let pkg_dir = dir.path().join("n642sp-pkg");
    let assert = cargo_bin_cmd!("aex")
        .args(["export"])
        .arg(n642sp_vehicle())
        .args(["--output-dir"])
        .arg(&pkg_dir)
        .args(["--format", "json"])
        .assert()
        .success();
    let outcome: Value = serde_json::from_slice(&assert.get_output().stdout)?;
    assert_eq!(
        outcome.get("vehicle_id").and_then(Value::as_str),
        Some("n642sp")
    );
    assert!(pkg_dir.join("syspack.json").is_file());
    assert!(pkg_dir.join("fdm/n642sp.xml").is_file());
    Ok(())
}
