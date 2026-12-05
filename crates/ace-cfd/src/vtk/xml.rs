use super::VtkError;
use std::io::Write;

pub(super) fn write_scalar_array<W: Write>(
    writer: &mut W,
    name: &str,
    values: impl Iterator<Item = f64>,
) -> Result<(), VtkError> {
    writeln!(
        writer,
        "        <DataArray type=\"Float64\" Name=\"{name}\" NumberOfComponents=\"1\" format=\"ascii\">"
    )?;
    write!(writer, "         ")?;
    for (idx, value) in values.enumerate() {
        check_finite(value)?;
        if idx > 0 && idx % 6 == 0 {
            writeln!(writer)?;
            write!(writer, "         ")?;
        }
        write!(writer, " {value:.17e}")?;
    }
    writeln!(writer)?;
    writeln!(writer, "        </DataArray>")?;
    Ok(())
}

pub(super) fn write_vector_array<W: Write>(
    writer: &mut W,
    name: &str,
    vectors: impl Iterator<Item = [f64; 3]>,
) -> Result<(), VtkError> {
    writeln!(
        writer,
        "        <DataArray type=\"Float64\" Name=\"{name}\" NumberOfComponents=\"3\" format=\"ascii\">"
    )?;
    for vec in vectors {
        for component in vec {
            check_finite(component)?;
        }
        writeln!(
            writer,
            "          {:.17e} {:.17e} {:.17e}",
            vec[0], vec[1], vec[2]
        )?;
    }
    writeln!(writer, "        </DataArray>")?;
    Ok(())
}

pub(super) fn write_field_scalar<W: Write>(
    writer: &mut W,
    name: &str,
    value: f64,
) -> Result<(), VtkError> {
    check_finite(value)?;
    writeln!(
        writer,
        "      <DataArray type=\"Float64\" Name=\"{name}\" NumberOfTuples=\"1\" format=\"ascii\">{value:.17e}</DataArray>"
    )?;
    Ok(())
}

pub(super) fn escape_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn check_finite(value: f64) -> Result<(), VtkError> {
    if !value.is_finite() {
        return Err(VtkError::Invalid("non-finite scalar value in vtk export"));
    }
    Ok(())
}
