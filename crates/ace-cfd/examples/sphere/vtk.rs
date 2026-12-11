use ace_cfd::{Conserved, FlowOperator, write_field_vts, write_wall_vtp};
use serde::Deserialize;
use std::error::Error;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use tracing::info;

#[derive(Deserialize)]
pub(super) struct SavedResult {
    pub(super) solution: SavedSolution,
    #[serde(default)]
    pub(super) mesh_vertices: Option<Vec<[f64; 3]>>,
}

#[derive(Deserialize)]
pub(super) struct SavedSolution {
    pub(super) state: Vec<Conserved>,
}

pub(super) fn load_saved_result(path: &Path) -> Result<SavedResult, Box<dyn Error>> {
    let bytes = std::fs::read(path)?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) fn resolve_vtk_paths(target: &Path) -> (PathBuf, PathBuf) {
    if target.extension().is_some_and(|ext| ext == "vts") {
        let wall = match target.file_stem().and_then(|s| s.to_str()) {
            Some(stem) => target.with_file_name(format!("{stem}_wall.vtp")),
            None => target.with_extension("vtp"),
        };
        return (target.to_path_buf(), wall);
    }
    let mut field_os = target.as_os_str().to_os_string();
    field_os.push("_field.vts");
    let mut wall_os = target.as_os_str().to_os_string();
    wall_os.push("_wall.vtp");
    (PathBuf::from(field_os), PathBuf::from(wall_os))
}

pub(super) fn export_vtk_blocking(
    op: &FlowOperator,
    state: &[Conserved],
    vertices: &[[f64; 3]],
    target: &Path,
) -> Result<(), Box<dyn Error>> {
    let (field_path, wall_path) = resolve_vtk_paths(target);
    let mut field_writer = BufWriter::new(File::create(&field_path)?);
    write_field_vts(op, state, vertices, &mut field_writer)?;
    let mut wall_writer = BufWriter::new(File::create(&wall_path)?);
    write_wall_vtp(op, state, vertices, &mut wall_writer)?;
    info!(
        field = %field_path.display(),
        wall = %wall_path.display(),
        "exported VTK field and wall artifacts"
    );
    Ok(())
}
