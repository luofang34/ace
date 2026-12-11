use std::io::Write;

use super::solver_1d::Ugks1DState;
use crate::{KineticGas, VtkError};

/// Writes a 1D UGKS/UGKWP profile as a VTK `PolyData` (`.vtp`) polyline.
pub fn write_ugks_profile_vtp<W: Write>(
    state: &Ugks1DState,
    gas: KineticGas,
    length_m: f64,
    writer: &mut W,
) -> Result<(), VtkError> {
    let n = state.macros.len();
    writeln!(writer, "<?xml version=\"1.0\"?>")?;
    writeln!(
        writer,
        "<VTKFile type=\"PolyData\" version=\"0.1\" byte_order=\"LittleEndian\">"
    )?;
    writeln!(writer, "  <PolyData>")?;
    writeln!(
        writer,
        "    <Piece NumberOfPoints=\"{n}\" NumberOfVerts=\"0\" NumberOfLines=\"1\" NumberOfStrips=\"0\" NumberOfPolys=\"0\">"
    )?;
    writeln!(
        writer,
        "      <Points><DataArray type=\"Float64\" NumberOfComponents=\"3\" format=\"ascii\">"
    )?;
    for x in &state.x_centers {
        writeln!(writer, "        {x:.12e} 0 0")?;
    }
    writeln!(writer, "      </DataArray></Points>")?;
    writeln!(
        writer,
        "      <Lines><DataArray type=\"Int32\" Name=\"connectivity\" format=\"ascii\">"
    )?;
    for i in 0..n {
        write!(writer, "{i} ")?;
    }
    writeln!(
        writer,
        "\n      </DataArray><DataArray type=\"Int32\" Name=\"offsets\" format=\"ascii\">{n}</DataArray></Lines>"
    )?;
    writeln!(writer, "      <PointData>")?;
    let mut rho = Vec::with_capacity(n);
    let mut vel = Vec::with_capacity(n);
    let mut pres = Vec::with_capacity(n);
    let mut temp = Vec::with_capacity(n);
    let mut mach = Vec::with_capacity(n);
    let mut kn = Vec::with_capacity(n);
    for (i, &w) in state.macros.iter().enumerate() {
        let p = gas.primitive(w, i)?;
        rho.push(p.density);
        vel.push(p.velocity);
        pres.push(p.pressure);
        temp.push(gas.temperature(p));
        mach.push(p.velocity / gas.sound_speed(p));
        kn.push(gas.mean_free_path(p) / length_m);
    }
    write_scalar_array(writer, "density", &rho)?;
    write_scalar_array(writer, "velocity", &vel)?;
    write_scalar_array(writer, "pressure", &pres)?;
    write_scalar_array(writer, "temperature", &temp)?;
    write_scalar_array(writer, "mach", &mach)?;
    write_scalar_array(writer, "heat_flux", &state.heat_flux)?;
    write_scalar_array(writer, "local_knudsen", &kn)?;
    writeln!(writer, "      </PointData>")?;
    writeln!(writer, "    </Piece>")?;
    writeln!(writer, "  </PolyData>")?;
    writeln!(writer, "</VTKFile>")?;
    Ok(())
}

fn write_scalar_array<W: Write>(
    writer: &mut W,
    name: &str,
    values: &[f64],
) -> Result<(), VtkError> {
    writeln!(
        writer,
        "        <DataArray type=\"Float64\" Name=\"{name}\" format=\"ascii\">"
    )?;
    for v in values {
        writeln!(writer, "          {v:.12e}")?;
    }
    writeln!(writer, "        </DataArray>")?;
    Ok(())
}
