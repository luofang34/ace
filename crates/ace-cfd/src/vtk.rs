//! Zero-dependency VTK XML exporters (`.vts`, `.vtp`, `.pvd`) for `ace-cfd`.

use crate::vector::norm;
use crate::{CfdError, Conserved, FlowOperator};
use std::io::Write;

mod xml;

#[cfg(test)]
mod tests;

/// Failure while validating inputs or writing a VTK XML artifact.
#[derive(Debug, thiserror::Error)]
pub enum VtkError {
    /// Underlying flow-operator evaluation error.
    #[error(transparent)]
    Cfd(#[from] CfdError),
    /// Output write error.
    #[error("vtk I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Geometry, state, or collection input did not match the expected contract.
    #[error("invalid vtk export input: {0}")]
    Invalid(&'static str),
}

/// Write a 2D axisymmetric meridian flow field and solver diagnostics as VTK `StructuredGrid` XML (`.vts`).
///
/// `vertices` must follow `ace-cfd` angle-major, wall-to-far-field ordering with
/// `(nr + 1) * (nt + 1)` points, which maps 1-to-1 to VTK `WholeExtent="0 nr 0 nt 0 0"`.
pub fn write_field_vts<W: Write>(
    op: &FlowOperator,
    state: &[Conserved],
    vertices: &[[f64; 3]],
    writer: &mut W,
) -> Result<(), VtkError> {
    let nr = op.mesh().radial_cells();
    let nt = op.mesh().angular_cells();
    validate_vertices(nr, nt, vertices)?;
    let diagnostics = op.cell_diagnostics(state)?;
    let balance = op.energy_balance(state)?;
    if diagnostics.len() != nr * nt {
        return Err(VtkError::Invalid(
            "cell diagnostic count does not match mesh dimensions",
        ));
    }

    writeln!(writer, "<?xml version=\"1.0\"?>")?;
    writeln!(
        writer,
        "<VTKFile type=\"StructuredGrid\" version=\"0.1\" byte_order=\"LittleEndian\">"
    )?;
    writeln!(
        writer,
        "  <StructuredGrid WholeExtent=\"0 {nr} 0 {nt} 0 0\">"
    )?;
    write_field_data(op, &balance, writer)?;
    writeln!(writer, "    <Piece Extent=\"0 {nr} 0 {nt} 0 0\">")?;
    writeln!(writer, "      <Points>")?;
    xml::write_vector_array(writer, "Points", vertices.iter().copied())?;
    writeln!(writer, "      </Points>")?;
    writeln!(
        writer,
        "      <CellData Scalars=\"mach\" Vectors=\"velocity\">"
    )?;
    write_cell_arrays(op, &diagnostics, writer)?;
    writeln!(writer, "      </CellData>")?;
    writeln!(writer, "    </Piece>")?;
    writeln!(writer, "  </StructuredGrid>")?;
    writeln!(writer, "</VTKFile>")?;
    Ok(())
}

/// Write the isothermal sphere wall profile as a VTK `PolyData` XML polyline (`.vtp`).
pub fn write_wall_vtp<W: Write>(
    op: &FlowOperator,
    state: &[Conserved],
    vertices: &[[f64; 3]],
    writer: &mut W,
) -> Result<(), VtkError> {
    let nr = op.mesh().radial_cells();
    let nt = op.mesh().angular_cells();
    validate_vertices(nr, nt, vertices)?;
    let wall = op.wall_samples(state)?;
    if wall.len() != nt {
        return Err(VtkError::Invalid(
            "wall sample count does not match angular cells",
        ));
    }
    let wall_points: Vec<[f64; 3]> = (0..=nt).map(|j| vertices[j * (nr + 1)]).collect();
    let point_count = wall_points.len();

    writeln!(writer, "<?xml version=\"1.0\"?>")?;
    writeln!(
        writer,
        "<VTKFile type=\"PolyData\" version=\"0.1\" byte_order=\"LittleEndian\">"
    )?;
    writeln!(writer, "  <PolyData>")?;
    writeln!(
        writer,
        "    <Piece NumberOfPoints=\"{point_count}\" NumberOfVerts=\"0\" NumberOfLines=\"{nt}\" NumberOfStrips=\"0\" NumberOfPolys=\"0\">"
    )?;
    writeln!(writer, "      <Points>")?;
    xml::write_vector_array(writer, "Points", wall_points.into_iter())?;
    writeln!(writer, "      </Points>")?;
    write_wall_lines(nt, writer)?;
    writeln!(writer, "      <CellData Scalars=\"wall_heat_flux\">")?;
    xml::write_scalar_array(writer, "theta", wall.iter().map(|w| w.theta))?;
    xml::write_scalar_array(
        writer,
        "theta_squared_mean",
        wall.iter().map(|w| w.theta_squared_mean),
    )?;
    xml::write_scalar_array(writer, "wall_heat_flux", wall.iter().map(|w| w.heat_flux))?;
    xml::write_scalar_array(writer, "wall_pressure", wall.iter().map(|w| w.pressure))?;
    xml::write_scalar_array(writer, "revolved_area", wall.iter().map(|w| w.area))?;
    writeln!(writer, "      </CellData>")?;
    writeln!(writer, "    </Piece>")?;
    writeln!(writer, "  </PolyData>")?;
    writeln!(writer, "</VTKFile>")?;
    Ok(())
}

/// Write a ParaView `.pvd` time-series collection referencing relative `.vts` or `.vtp` files.
pub fn write_pvd_series<W: Write>(entries: &[(f64, &str)], writer: &mut W) -> Result<(), VtkError> {
    if entries.is_empty() {
        return Err(VtkError::Invalid(
            "pvd series must contain at least one entry",
        ));
    }
    writeln!(writer, "<?xml version=\"1.0\"?>")?;
    writeln!(
        writer,
        "<VTKFile type=\"Collection\" version=\"0.1\" byte_order=\"LittleEndian\">"
    )?;
    writeln!(writer, "  <Collection>")?;
    for &(timestep, file) in entries {
        if !timestep.is_finite() {
            return Err(VtkError::Invalid("non-finite pvd timestep"));
        }
        if file.is_empty() {
            return Err(VtkError::Invalid("empty pvd dataset path"));
        }
        let escaped = xml::escape_attr(file);
        writeln!(
            writer,
            "    <DataSet timestep=\"{timestep:.17e}\" group=\"\" part=\"0\" file=\"{escaped}\"/>"
        )?;
    }
    writeln!(writer, "  </Collection>")?;
    writeln!(writer, "</VTKFile>")?;
    Ok(())
}

fn validate_vertices(nr: usize, nt: usize, vertices: &[[f64; 3]]) -> Result<(), VtkError> {
    let expected = (nr + 1)
        .checked_mul(nt + 1)
        .ok_or(VtkError::Invalid("mesh vertex count overflow"))?;
    if vertices.len() != expected {
        return Err(VtkError::Invalid(
            "vertex count does not match (radial_cells + 1) * (angular_cells + 1)",
        ));
    }
    if vertices
        .iter()
        .flat_map(|v| v.iter())
        .any(|c| !c.is_finite())
    {
        return Err(VtkError::Invalid("non-finite mesh vertex coordinate"));
    }
    Ok(())
}

fn write_field_data<W: Write>(
    op: &FlowOperator,
    balance: &crate::EnergyBalance,
    writer: &mut W,
) -> Result<(), VtkError> {
    writeln!(writer, "    <FieldData>")?;
    xml::write_field_scalar(writer, "wall_power", balance.wall_power)?;
    xml::write_field_scalar(writer, "inflow_power", balance.inflow_power)?;
    xml::write_field_scalar(writer, "outflow_power", balance.outflow_power)?;
    xml::write_field_scalar(writer, "axis_power", balance.axis_power)?;
    xml::write_field_scalar(writer, "volume_energy_rate", balance.volume_energy_rate)?;
    xml::write_field_scalar(
        writer,
        "absolute_volume_energy_rate",
        balance.absolute_volume_energy_rate,
    )?;
    xml::write_field_scalar(writer, "closure_error", balance.closure_error)?;
    xml::write_field_scalar(writer, "wall_temperature", op.wall_temperature())?;
    xml::write_field_scalar(writer, "radius", op.mesh().radius())?;
    xml::write_field_scalar(
        writer,
        "curved_geometry",
        if op.mesh().is_curved() { 1.0 } else { 0.0 },
    )?;
    writeln!(writer, "    </FieldData>")?;
    Ok(())
}

fn write_cell_arrays<W: Write>(
    op: &FlowOperator,
    diagnostics: &[crate::CellDiagnostic],
    writer: &mut W,
) -> Result<(), VtkError> {
    let gas = op.gas();
    xml::write_scalar_array(
        writer,
        "density",
        diagnostics.iter().map(|d| d.primitive.density),
    )?;
    xml::write_scalar_array(
        writer,
        "pressure",
        diagnostics.iter().map(|d| d.primitive.pressure),
    )?;
    xml::write_scalar_array(
        writer,
        "temperature",
        diagnostics.iter().map(|d| d.temperature_mean),
    )?;
    xml::write_scalar_array(
        writer,
        "speed_of_sound",
        diagnostics.iter().map(|d| gas.sound_speed(d.primitive)),
    )?;
    xml::write_scalar_array(
        writer,
        "mach",
        diagnostics
            .iter()
            .map(|d| norm(d.primitive.velocity) / gas.sound_speed(d.primitive)),
    )?;
    xml::write_scalar_array(
        writer,
        "total_energy",
        diagnostics.iter().map(|d| d.mean_state[4]),
    )?;
    xml::write_scalar_array(
        writer,
        "shock_sensor",
        diagnostics.iter().map(|d| d.shock_sensor),
    )?;
    xml::write_scalar_array(
        writer,
        "pressure_model_defect",
        diagnostics.iter().map(|d| d.pressure_model_defect),
    )?;
    xml::write_scalar_array(writer, "time_step", diagnostics.iter().map(|d| d.time_step))?;
    xml::write_scalar_array(
        writer,
        "residual_rho",
        diagnostics.iter().map(|d| d.residual[0]),
    )?;
    xml::write_scalar_array(
        writer,
        "residual_energy",
        diagnostics.iter().map(|d| d.residual[4]),
    )?;
    xml::write_scalar_array(
        writer,
        "residual_rms",
        diagnostics.iter().map(|d| {
            let sum_sq: f64 = d.residual.iter().map(|v| v * v).sum();
            (sum_sq / 5.0).sqrt()
        }),
    )?;
    xml::write_vector_array(
        writer,
        "velocity",
        diagnostics.iter().map(|d| d.primitive.velocity),
    )?;
    xml::write_vector_array(
        writer,
        "momentum",
        diagnostics
            .iter()
            .map(|d| [d.mean_state[1], d.mean_state[2], d.mean_state[3]]),
    )?;
    xml::write_vector_array(
        writer,
        "grad_pressure",
        diagnostics.iter().map(|d| d.gradient[4]),
    )?;
    xml::write_vector_array(
        writer,
        "grad_temperature",
        diagnostics.iter().map(|d| d.gradient[5]),
    )?;
    Ok(())
}

fn write_wall_lines<W: Write>(nt: usize, writer: &mut W) -> Result<(), VtkError> {
    writeln!(writer, "      <Lines>")?;
    writeln!(
        writer,
        "        <DataArray type=\"Int32\" Name=\"connectivity\" format=\"ascii\">"
    )?;
    write!(writer, "         ")?;
    for j in 0..nt {
        write!(writer, " {j} {}", j + 1)?;
    }
    writeln!(writer)?;
    writeln!(writer, "        </DataArray>")?;
    writeln!(
        writer,
        "        <DataArray type=\"Int32\" Name=\"offsets\" format=\"ascii\">"
    )?;
    write!(writer, "         ")?;
    for j in 1..=nt {
        write!(writer, " {}", j * 2)?;
    }
    writeln!(writer)?;
    writeln!(writer, "        </DataArray>")?;
    writeln!(writer, "      </Lines>")?;
    Ok(())
}
