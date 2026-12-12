use std::io::Write;

use super::solver::ReactiveDetonationSolver;
use crate::vtk::VtkError;

/// Exports reactive detonation pressure, temperature, velocity, fuel mass fraction, and heat release to `.vtu`.
pub fn write_reactive_vtu<W: Write>(
    solver: &ReactiveDetonationSolver,
    writer: &mut W,
) -> Result<(), VtkError> {
    let prims = solver.primitives()?;
    let mesh = solver.mesh();
    let n_pts = mesh.vertices.len();
    let n_cells = mesh.num_cells();

    writeln!(writer, "<?xml version=\"1.0\"?>")?;
    writeln!(
        writer,
        "<VTKFile type=\"UnstructuredGrid\" version=\"0.1\" byte_order=\"LittleEndian\">"
    )?;
    writeln!(writer, "  <UnstructuredGrid>")?;
    writeln!(
        writer,
        "    <Piece NumberOfPoints=\"{n_pts}\" NumberOfCells=\"{n_cells}\">"
    )?;
    writeln!(writer, "      <Points>")?;
    writeln!(
        writer,
        "        <DataArray type=\"Float64\" NumberOfComponents=\"3\" format=\"ascii\">"
    )?;
    for p in &mesh.vertices {
        writeln!(writer, "          {:.8e} {:.8e} {:.8e}", p[0], p[1], p[2])?;
    }
    writeln!(writer, "        </DataArray>")?;
    writeln!(writer, "      </Points>")?;
    writeln!(writer, "      <Cells>")?;
    writeln!(
        writer,
        "        <DataArray type=\"Int32\" Name=\"connectivity\" format=\"ascii\">"
    )?;
    for h in &mesh.cell_hex_vertices {
        writeln!(
            writer,
            "          {} {} {} {} {} {} {} {}",
            h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]
        )?;
    }
    writeln!(writer, "        </DataArray>")?;
    writeln!(
        writer,
        "        <DataArray type=\"Int32\" Name=\"offsets\" format=\"ascii\">"
    )?;
    for i in 0..n_cells {
        writeln!(writer, "          {}", (i + 1) * 8)?;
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
    writeln!(writer, "      <CellData Scalars=\"pressure_pa\">")?;
    write_scalar(writer, "pressure_pa", prims.iter().map(|p| p.pressure))?;
    write_scalar(
        writer,
        "temperature_k",
        prims.iter().map(|p| p.temperature_k),
    )?;
    let fi = solver.mixture().fuel_index;
    write_scalar(writer, "y_fuel", prims.iter().map(|p| p.mass_fractions[fi]))?;
    write_scalar(
        writer,
        "heat_release_w_m3",
        solver.heat_release().iter().copied(),
    )?;
    writeln!(writer, "      </CellData>")?;
    writeln!(writer, "    </Piece>")?;
    writeln!(writer, "  </UnstructuredGrid>")?;
    writeln!(writer, "</VTKFile>")?;
    Ok(())
}

fn write_scalar<W: Write>(
    writer: &mut W,
    name: &str,
    vals: impl Iterator<Item = f64>,
) -> Result<(), VtkError> {
    writeln!(
        writer,
        "        <DataArray type=\"Float64\" Name=\"{name}\" format=\"ascii\">"
    )?;
    for v in vals {
        writeln!(writer, "          {v:.8e}")?;
    }
    writeln!(writer, "        </DataArray>")?;
    Ok(())
}
