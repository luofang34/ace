use std::path::Path;

use ace_cfd::{
    Convection, FlowOperator, IdealGas, Mesh, Outflow, Primitive, SolverConfig, SphereGrid, solve,
    write_field_vts, write_wall_vtp,
};

use super::write_text_file;
use crate::{
    FluidProblemSpec, GeometrySpec, OrchestratorError, UnifiedFlowSummary, WallThermalBoundary,
};

pub(super) fn run_live(
    spec: &FluidProblemSpec,
    output_dir: &Path,
) -> Result<(UnifiedFlowSummary, Vec<String>), OrchestratorError> {
    let GeometrySpec::SphereForebody {
        radius_m,
        outer_radius_m,
        radial_cells,
        angular_cells,
        stretching,
    } = spec.geometry
    else {
        return Err(OrchestratorError::InvalidProblem {
            field: "geometry",
            detail: "native ace-cfd live execution supports only SphereForebody".into(),
        });
    };
    let wall_temp = match spec.wall {
        WallThermalBoundary::Isothermal { temperature_k } => temperature_k,
        WallThermalBoundary::Adiabatic => spec.freestream.temperature_k,
        WallThermalBoundary::RadiativeEquilibrium { .. } => 1_500.0,
    };
    let f = &spec.freestream;
    let grid = SphereGrid {
        radius: radius_m,
        outer_radius: outer_radius_m,
        radial_cells,
        angular_cells,
        stretching,
        shock_shape_mach: None,
    };
    let vertices = grid.vertices()?;
    let mesh = Mesh::from_vertices(grid, &vertices)?;
    let gas = IdealGas {
        gamma: f.gamma,
        gas_constant: f.gas_constant_j_kg_k,
        viscosity: f.viscosity_pa_s,
        conductivity: f.conductivity_w_m_k,
    };
    let inflow = Primitive {
        density: f.density_kg_m3,
        velocity: [f.speed_m_s, 0.0, 0.0],
        pressure: f.pressure_pa,
    };
    let op = FlowOperator::new(mesh, gas, inflow, wall_temp)?
        .with_convection(Convection::Ausmdv)
        .with_outflow(Outflow::ZeroGradient);
    let config = SolverConfig {
        cfl: 0.45,
        max_steps: 200,
        first_order_steps: 40,
        check_interval: 40,
        residual_tolerance: 1.0e-5,
        heat_flux_tolerance: 1.0e-4,
    };
    let sol = solve(&op, config, None)?;
    let field_name = format!("{}_field.vts", spec.name);
    let wall_name = format!("{}_wall.vtp", spec.name);
    let field_path = output_dir.join(&field_name);
    let wall_path = output_dir.join(&wall_name);
    let mut field_writer =
        std::io::BufWriter::new(std::fs::File::create(&field_path).map_err(|source| {
            OrchestratorError::Io {
                path: field_path.display().to_string(),
                source,
            }
        })?);
    let mut wall_writer =
        std::io::BufWriter::new(std::fs::File::create(&wall_path).map_err(|source| {
            OrchestratorError::Io {
                path: wall_path.display().to_string(),
                source,
            }
        })?);
    write_field_vts(&op, &sol.state, &vertices, &mut field_writer)?;
    write_wall_vtp(&op, &sol.state, &vertices, &mut wall_writer)?;
    let latest = sol.history.last();
    let max_wall_pressure_pa = sol.wall.iter().map(|w| w.pressure).fold(0.0_f64, f64::max);
    let summary = UnifiedFlowSummary {
        executed_live: true,
        converged: sol.converged,
        cd: None,
        cl: None,
        stagnation_heat_flux_w_m2: latest.map(|h| h.nose_heat_flux),
        integrated_heating_w: latest.map(|h| h.integrated_heating),
        max_wall_pressure_pa: Some(max_wall_pressure_pa),
        ..UnifiedFlowSummary::default()
    };
    Ok((summary, vec![field_name, wall_name]))
}

pub(super) fn write_case_bundle(
    spec: &FluidProblemSpec,
    output_dir: &Path,
) -> Result<(Vec<String>, String), OrchestratorError> {
    let json = serde_json::to_string_pretty(spec)?;
    let name = "ace_cfd_case.json";
    write_text_file(&output_dir.join(name), &json)?;
    Ok((
        vec![name.into()],
        "cargo run --release -p ace-cfd --example sphere".into(),
    ))
}
