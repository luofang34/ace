//! End-to-end `aex export` and `aex edit --from-feedback` closed-loop CLI tests.
#![cfg(test)]

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::error::Error;
use std::path::PathBuf;

fn c172_example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/c172/vehicle.json")
}

#[test]
fn export_produces_verified_syspack_directory() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let pkg_dir = dir.path().join("c172-pkg");
    let assert = cargo_bin_cmd!("aex")
        .args(["export"])
        .arg(c172_example())
        .args(["--output-dir"])
        .arg(&pkg_dir)
        .args(["--format", "json"])
        .assert()
        .success();
    let outcome: Value = serde_json::from_slice(&assert.get_output().stdout)?;
    assert_eq!(outcome["vehicle_id"], "c172_class_reference");
    assert!(pkg_dir.join("syspack.json").is_file());
    assert!(pkg_dir.join("fdm/c172_class_reference.xml").is_file());
    Ok(())
}

#[test]
fn edit_from_feedback_updates_parameters_and_rejects_id_mismatch() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let vehicle = dir.path().join("vehicle.json");
    std::fs::copy(c172_example(), &vehicle)?;

    let fb = dir.path().join("feedback.json");
    std::fs::write(
        &fb,
        serde_json::to_vec_pretty(&json!({
            "vehicle_id": "c172_class_reference",
            "updates": [
                { "parameter": "aero.oswald", "value": 0.745, "unit": "1" },
                { "parameter": "propeller.efficiency", "value": 0.79, "unit": "1" }
            ]
        }))?,
    )?;

    let save_as = dir.path().join("vehicle-flown.json");
    let assert = cargo_bin_cmd!("aex")
        .args(["edit"])
        .arg(&vehicle)
        .args(["--from-feedback"])
        .arg(&fb)
        .args(["--save-as"])
        .arg(&save_as)
        .args(["--format", "json"])
        .assert()
        .success();
    let outcome: Value = serde_json::from_slice(&assert.get_output().stdout)?;
    assert_eq!(outcome["revision"], 1);
    let updated: Value = serde_json::from_slice(&std::fs::read(&save_as)?)?;
    assert_eq!(
        updated["parameters"]["aero.oswald"]["value"]["value"],
        0.745
    );
    assert_eq!(
        updated["parameters"]["propeller.efficiency"]["value"]["value"],
        0.79
    );

    let wrong_fb = dir.path().join("wrong.json");
    std::fs::write(
        &wrong_fb,
        serde_json::to_vec_pretty(&json!({
            "vehicle_id": "other_aircraft",
            "updates": []
        }))?,
    )?;
    let fail = cargo_bin_cmd!("aex")
        .args(["edit"])
        .arg(&vehicle)
        .args(["--from-feedback"])
        .arg(&wrong_fb)
        .args(["--format", "json"])
        .assert()
        .failure();
    let err: Value = serde_json::from_slice(&fail.get_output().stdout)?;
    assert_eq!(err["error"]["code"], "VEHICLE_ID_MISMATCH");
    Ok(())
}
