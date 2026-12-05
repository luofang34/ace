use std::io::Write;

use super::solver::Ugkwp3DSolver;
use crate::VtkError;

/// Metadata header matching `ace-cfd-orchestrator::VtkFieldDataContract`.
#[derive(Debug, Clone)]
pub struct Vtk3DMetadata<'a> {
    /// Problem identifier string.
    pub problem_name: &'a str,
    /// Solver backend tag (e.g. `"ace_ugks_native"`).
    pub solver_backend: &'a str,
    /// Reference Reynolds number.
    pub reynolds: f64,
    /// Reference Mach number.
    pub mach: f64,
    /// Reference Knudsen number.
    pub knudsen: f64,
    /// Reference static pressure in Pa.
    pub reference_pressure_pa: f64,
    /// Reference static temperature in K.
    pub reference_temperature_k: f64,
}

/// Exports the 3D unstructured / octree mesh and UGKWP flow diagnostics to VTK XML `UnstructuredGrid` (`.vtu`).
pub fn write_ugkwp3d_vtu<W: Write>(
    solver: &Ugkwp3DSolver,
    meta: &Vtk3DMetadata<'_>,
    writer: &mut W,
) -> Result<(), VtkError> {
    let mesh = solver.mesh();
    let n_pts = mesh.vertices.len();
    let n_cells = mesh.num_cells();
    if n_cells == 0 || n_pts == 0 {
        return Err(VtkError::Invalid("empty mesh in write_ugkwp3d_vtu"));
    }

    let mut density = Vec::with_capacity(n_cells);
    let mut pressure = Vec::with_capacity(n_cells);
    let mut temperature_tr = Vec::with_capacity(n_cells);
    let mut temperature_v = Vec::with_capacity(n_cells);
    let mut mach = Vec::with_capacity(n_cells);
    let mut local_kn = Vec::with_capacity(n_cells);
    let mut wave_fraction = Vec::with_capacity(n_cells);
    let mut eddy_ratio = Vec::with_capacity(n_cells);
    let mut solid_mask = Vec::with_capacity(n_cells);
    let mut velocity = Vec::with_capacity(n_cells);

    for (i, &w) in solver.macros().iter().enumerate() {
        let p = solver.gas.primitive(w, i)?;
        let a = solver.gas.sound_speed(p).max(1.0e-12);
        let spd = (p.velocity[0] * p.velocity[0]
            + p.velocity[1] * p.velocity[1]
            + p.velocity[2] * p.velocity[2])
            .sqrt();
        let l_ref = mesh.cell_wall_distance[i].max(mesh.cell_size(i));
        density.push(p.density);
        pressure.push(p.pressure);
        temperature_tr.push(p.temperature_tr);
        temperature_v.push(p.temperature_v);
        mach.push(spd / a);
        local_kn.push(solver.gas.mean_free_path(p) / l_ref);
        wave_fraction.push(if w[0] > 0.0 {
            (solver.wave[i][0] / w[0]).clamp(0.0, 1.0)
        } else {
            1.0
        });
        eddy_ratio.push(solver.eddy_ratio[i]);
        solid_mask.push(if mesh.cell_is_solid[i] { 1.0 } else { 0.0 });
        velocity.push(p.velocity);
    }

    writeln!(writer, "<?xml version=\"1.0\"?>")?;
    writeln!(
        writer,
        "<VTKFile type=\"UnstructuredGrid\" version=\"0.1\" byte_order=\"LittleEndian\">"
    )?;
    writeln!(writer, "  <UnstructuredGrid>")?;
    writeln!(writer, "    <FieldData>")?;
    write_field_string(writer, "problem_name", meta.problem_name)?;
    write_field_string(writer, "solver_backend", meta.solver_backend)?;
    write_field_scalar(writer, "reynolds", meta.reynolds)?;
    write_field_scalar(writer, "mach", meta.mach)?;
    write_field_scalar(writer, "knudsen", meta.knudsen)?;
    write_field_scalar(writer, "reference_pressure_pa", meta.reference_pressure_pa)?;
    write_field_scalar(
        writer,
        "reference_temperature_k",
        meta.reference_temperature_k,
    )?;
    writeln!(writer, "    </FieldData>")?;
    writeln!(
        writer,
        "    <Piece NumberOfPoints=\"{n_pts}\" NumberOfCells=\"{n_cells}\">"
    )?;
    writeln!(writer, "      <Points>")?;
    writeln!(
        writer,
        "        <DataArray type=\"Float64\" Name=\"Points\" NumberOfComponents=\"3\" format=\"ascii\">"
    )?;
    for pt in &mesh.vertices {
        writeln!(
            writer,
            "          {:.12e} {:.12e} {:.12e}",
            pt[0], pt[1], pt[2]
        )?;
    }
    writeln!(writer, "        </DataArray>")?;
    writeln!(writer, "      </Points>")?;
    writeln!(writer, "      <Cells>")?;
    writeln!(
        writer,
        "        <DataArray type=\"Int32\" Name=\"connectivity\" format=\"ascii\">"
    )?;
    for hex in &mesh.cell_hex_vertices {
        writeln!(
            writer,
            "          {} {} {} {} {} {} {} {}",
            hex[0], hex[1], hex[2], hex[3], hex[4], hex[5], hex[6], hex[7]
        )?;
    }
    writeln!(writer, "        </DataArray>")?;
    writeln!(
        writer,
        "        <DataArray type=\"Int32\" Name=\"offsets\" format=\"ascii\">"
    )?;
    for idx in 1..=n_cells {
        writeln!(writer, "          {}", idx * 8)?;
    }
    writeln!(writer, "        </DataArray>")?;
    writeln!(
        writer,
        "        <DataArray type=\"UInt8\" Name=\"types\" format=\"ascii\">"
    )?;
    for _ in 0..n_cells {
        writeln!(writer, "          12")?;
    }
    writeln!(writer, "        </DataArray>")?;
    writeln!(writer, "      </Cells>")?;
    writeln!(
        writer,
        "      <CellData Scalars=\"mach\" Vectors=\"velocity\">"
    )?;
    write_scalar_array(writer, "density", &density)?;
    write_scalar_array(writer, "pressure", &pressure)?;
    write_scalar_array(writer, "temperature_tr", &temperature_tr)?;
    write_scalar_array(writer, "temperature_v", &temperature_v)?;
    write_scalar_array(writer, "mach", &mach)?;
    write_scalar_array(writer, "local_knudsen", &local_kn)?;
    write_scalar_array(writer, "wave_fraction", &wave_fraction)?;
    write_scalar_array(writer, "eddy_viscosity_ratio", &eddy_ratio)?;
    write_scalar_array(writer, "solid_mask", &solid_mask)?;
    writeln!(
        writer,
        "        <DataArray type=\"Float64\" Name=\"velocity\" NumberOfComponents=\"3\" format=\"ascii\">"
    )?;
    for v in &velocity {
        writeln!(
            writer,
            "          {:.12e} {:.12e} {:.12e}",
            v[0], v[1], v[2]
        )?;
    }
    writeln!(writer, "        </DataArray>")?;
    writeln!(writer, "      </CellData>")?;
    writeln!(writer, "    </Piece>")?;
    writeln!(writer, "  </UnstructuredGrid>")?;
    writeln!(writer, "</VTKFile>")?;
    Ok(())
}

fn write_field_string<W: Write>(w: &mut W, name: &str, value: &str) -> Result<(), VtkError> {
    writeln!(
        w,
        "      <DataArray type=\"String\" Name=\"{name}\" NumberOfTuples=\"1\" format=\"ascii\">{value}</DataArray>"
    )?;
    Ok(())
}

fn write_field_scalar<W: Write>(w: &mut W, name: &str, value: f64) -> Result<(), VtkError> {
    writeln!(
        w,
        "      <DataArray type=\"Float64\" Name=\"{name}\" NumberOfTuples=\"1\" format=\"ascii\">{value:.12e}</DataArray>"
    )?;
    Ok(())
}

fn write_scalar_array<W: Write>(w: &mut W, name: &str, vals: &[f64]) -> Result<(), VtkError> {
    writeln!(
        w,
        "        <DataArray type=\"Float64\" Name=\"{name}\" format=\"ascii\">"
    )?;
    for &v in vals {
        writeln!(w, "          {v:.12e}")?;
    }
    writeln!(w, "        </DataArray>")?;
    Ok(())
}
