use super::*;
use crate::{IdealGas, Mesh, Primitive, SolverConfig, SphereGrid, solve};

fn sample_case() -> (SphereGrid, Vec<[f64; 3]>, FlowOperator, Vec<Conserved>) {
    let grid = SphereGrid {
        radius: 0.01,
        outer_radius: 0.025,
        radial_cells: 6,
        angular_cells: 6,
        stretching: 2.0,
        shock_shape_mach: None,
    };
    let vertices = grid.vertices().unwrap();
    let mesh = Mesh::from_vertices(grid, &vertices).unwrap();
    let gas = IdealGas {
        gamma: 1.4,
        gas_constant: 287.05,
        viscosity: 1.8e-4,
        conductivity: 0.25,
    };
    let inflow = Primitive {
        density: 0.0035,
        velocity: [1000.0, 0.0, 0.0],
        pressure: 300.0,
    };
    let op = FlowOperator::new(mesh, gas, inflow, 300.0).unwrap();
    let config = SolverConfig {
        cfl: 0.2,
        max_steps: 4,
        first_order_steps: 2,
        check_interval: 2,
        residual_tolerance: 1e-6,
        heat_flux_tolerance: 1e-5,
    };
    let solution = solve(&op, config, None).unwrap();
    (grid, vertices, op, solution.state)
}

#[test]
fn writes_structured_grid_wall_polydata_and_pvd() {
    let (_grid, vertices, op, state) = sample_case();
    let mut vts_buf = Vec::new();
    write_field_vts(&op, &state, &vertices, &mut vts_buf).unwrap();
    let vts = String::from_utf8(vts_buf).unwrap();
    assert!(vts.contains("<StructuredGrid WholeExtent=\"0 6 0 6 0 0\">"));
    assert!(vts.contains("Name=\"closure_error\""));
    assert!(vts.contains("Name=\"mach\""));
    assert!(vts.contains("Name=\"shock_sensor\""));
    assert!(vts.contains("Name=\"residual_rms\""));
    assert!(vts.contains("Name=\"grad_temperature\" NumberOfComponents=\"3\""));

    let mut vtp_buf = Vec::new();
    write_wall_vtp(&op, &state, &vertices, &mut vtp_buf).unwrap();
    let vtp = String::from_utf8(vtp_buf).unwrap();
    assert!(vtp.contains("NumberOfPoints=\"7\" NumberOfVerts=\"0\" NumberOfLines=\"6\""));
    assert!(vtp.contains("Name=\"wall_heat_flux\""));
    assert!(vtp.contains("Name=\"wall_pressure\""));
    assert!(vtp.contains("Name=\"revolved_area\""));

    let mut pvd_buf = Vec::new();
    write_pvd_series(&[(0.0, "step_0&a.vts"), (1.0, "step_1.vts")], &mut pvd_buf).unwrap();
    let pvd = String::from_utf8(pvd_buf).unwrap();
    assert!(pvd.contains("<VTKFile type=\"Collection\""));
    assert!(pvd.contains("file=\"step_0&amp;a.vts\""));
}

#[test]
fn rejects_mismatched_vertices_or_empty_pvd() {
    let (_grid, mut vertices, op, state) = sample_case();
    let mut buf = Vec::new();
    assert!(matches!(
        write_field_vts(&op, &state, &vertices[..10], &mut buf),
        Err(VtkError::Invalid(_))
    ));
    vertices[0][0] = f64::NAN;
    assert!(matches!(
        write_wall_vtp(&op, &state, &vertices, &mut buf),
        Err(VtkError::Invalid(_))
    ));
    assert!(matches!(
        write_pvd_series(&[], &mut buf),
        Err(VtkError::Invalid(_))
    ));
}
