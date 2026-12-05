use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ace_export::{AceCompileOptions, compile_ace_vehicle_to_syspack, write_syspack_to_dir};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::domain::diagnostic::{AexError, AexResult};

/// Summary returned after exporting an `ace-rs` vehicle into a `syspack` directory.
#[derive(Debug, Serialize)]
pub(crate) struct ExportOutcome {
    pub vehicle_id: String,
    pub vehicle_name: String,
    pub revision: u64,
    pub output_dir: PathBuf,
    pub manifest_sha256: String,
}

/// Synthesize any overrides onto `scenario` and compile it into a verified `syspack` directory.
pub(crate) fn export_blocking(
    scenario: &Path,
    output_dir: &Path,
    overrides: &BTreeMap<String, String>,
) -> AexResult<ExportOutcome> {
    let mut session = super::synthesis::open_blocking(scenario, overrides)?;
    let _snapshot = session.run()?;
    let model = session.model();
    let source =
        compile_ace_vehicle_to_syspack(model, &AceCompileOptions::default()).map_err(|err| {
            AexError::validation(
                "EXPORT_FAILED",
                scenario.display().to_string(),
                err.to_string(),
            )
        })?;
    write_syspack_to_dir(&source, output_dir).map_err(|err| {
        AexError::validation(
            "EXPORT_WRITE_FAILED",
            output_dir.display().to_string(),
            err.to_string(),
        )
    })?;
    let manifest_bytes =
        std::fs::read(output_dir.join("syspack.json")).map_err(|source| AexError::Read {
            path: output_dir.join("syspack.json"),
            source,
        })?;
    let manifest_sha256 = hex::encode(Sha256::digest(&manifest_bytes));
    Ok(ExportOutcome {
        vehicle_id: model.id.clone(),
        vehicle_name: model.name.clone(),
        revision: model.revision,
        output_dir: output_dir.to_path_buf(),
        manifest_sha256,
    })
}
