use ace_cfd::{
    Convection, FlowOperator, IdealGas, Mesh, Outflow, Primitive, SolverConfig, SphereGrid, solve,
    write_field_vts, write_wall_vtp,
};
use ace_engine::{
    AnalysisContext, AnalysisPlugin, Fidelity, PluginIdentity, PluginOutput, PluginSpec,
    SolverError,
};
use ace_model::{
    AnalysisMode, Artifact, DomainBound, DomainVariable, Quantity, Unit, ValidityDomain,
};
use std::collections::BTreeMap;

const ID: &str = "aerothermal.sphere_forebody";
const GAMMA_AIR: f64 = 1.4;
const R_AIR_J_KG_K: f64 = 287.05;

/// Axisymmetric laminar compressible Navier-Stokes forebody aerothermal solver (`ace-cfd`).
pub(super) struct SphereForebody {
    spec: PluginSpec,
}

impl SphereForebody {
    pub fn new() -> Self {
        Self {
            spec: PluginSpec {
                mode: AnalysisMode::Scalar,
                domain: domain(),
                identity: PluginIdentity {
                    id: ID.into(),
                    version: "1".into(),
                    fidelity: Fidelity::HighFidelity,
                    code_revision: ace_engine::implementation_identity().digest,
                },
                inputs: BTreeMap::from([
                    ("radius".into(), Unit::Meter.into()),
                    ("outer_radius".into(), Unit::Meter.into()),
                    (
                        "freestream_density".into(),
                        Unit::KilogramPerCubicMeter.into(),
                    ),
                    ("freestream_speed".into(), Unit::MeterPerSecond.into()),
                    ("freestream_pressure".into(), Unit::Pascal.into()),
                    ("wall_temperature".into(), Unit::Kelvin.into()),
                    ("viscosity".into(), Unit::PascalSecond.into()),
                    ("conductivity".into(), Unit::WattPerMeterKelvin.into()),
                    ("radial_cells".into(), Unit::Ratio.into()),
                    ("angular_cells".into(), Unit::Ratio.into()),
                    ("stretching".into(), Unit::Ratio.into()),
                    ("max_steps".into(), Unit::Ratio.into()),
                ]),
                outputs: BTreeMap::from([
                    (
                        "stagnation_heat_flux".into(),
                        Unit::WattPerSquareMeter.into(),
                    ),
                    ("integrated_heating".into(), Unit::Watt.into()),
                    ("max_wall_pressure".into(), Unit::Pascal.into()),
                    ("energy_closure_error".into(), Unit::Watt.into()),
                    ("converged_steps".into(), Unit::Ratio.into()),
                ]),
            },
        }
    }
}

impl AnalysisPlugin for SphereForebody {
    fn spec(&self) -> &PluginSpec {
        &self.spec
    }

    fn evaluate(
        &self,
        inputs: &BTreeMap<String, Quantity>,
        _: &AnalysisContext<'_>,
    ) -> Result<PluginOutput, SolverError> {
        let radius = value(inputs, "radius")?;
        let outer_radius = value(inputs, "outer_radius")?;
        if outer_radius <= radius {
            return Err(SolverError::Failed(
                "outer_radius must exceed sphere radius".into(),
            ));
        }
        let radial_cells = integer_port(inputs, "radial_cells")?;
        let angular_cells = integer_port(inputs, "angular_cells")?;
        let max_steps = integer_port(inputs, "max_steps")?;
        let grid = SphereGrid {
            radius,
            outer_radius,
            radial_cells,
            angular_cells,
            stretching: value(inputs, "stretching")?,
            shock_shape_mach: None,
        };
        let gas = IdealGas {
            gamma: GAMMA_AIR,
            gas_constant: R_AIR_J_KG_K,
            viscosity: value(inputs, "viscosity")?,
            conductivity: value(inputs, "conductivity")?,
        };
        let inflow = Primitive {
            density: value(inputs, "freestream_density")?,
            velocity: [value(inputs, "freestream_speed")?, 0.0, 0.0],
            pressure: value(inputs, "freestream_pressure")?,
        };
        let wall_temperature = value(inputs, "wall_temperature")?;

        let vertices = grid
            .vertices()
            .map_err(|source| external(&self.spec.identity.id, source))?;
        let mesh = Mesh::from_vertices(grid, &vertices)
            .map_err(|source| external(&self.spec.identity.id, source))?;
        let op = FlowOperator::new(mesh, gas, inflow, wall_temperature)
            .map_err(|source| external(&self.spec.identity.id, source))?
            .with_convection(Convection::Ausmdv)
            .with_outflow(Outflow::ZeroGradient);

        let check_interval = (max_steps / 20).clamp(10, 200);
        let config = SolverConfig {
            cfl: 0.5,
            max_steps,
            first_order_steps: 200.min(max_steps / 4),
            check_interval,
            residual_tolerance: 1e-6,
            heat_flux_tolerance: 1e-5,
        };
        let solution =
            solve(&op, config, None).map_err(|source| external(&self.spec.identity.id, source))?;
        let balance = op
            .energy_balance(&solution.state)
            .map_err(|source| external(&self.spec.identity.id, source))?;

        let mut vts_bytes = Vec::new();
        write_field_vts(&op, &solution.state, &vertices, &mut vts_bytes)
            .map_err(|source| external(&self.spec.identity.id, source))?;
        let mut vtp_bytes = Vec::new();
        write_wall_vtp(&op, &solution.state, &vertices, &mut vtp_bytes)
            .map_err(|source| external(&self.spec.identity.id, source))?;
        let vts_text = String::from_utf8(vts_bytes)
            .map_err(|source| SolverError::Failed(format!("invalid UTF-8 VTS export: {source}")))?;
        let vtp_text = String::from_utf8(vtp_bytes)
            .map_err(|source| SolverError::Failed(format!("invalid UTF-8 VTP export: {source}")))?;

        let generator = self.spec.identity.generator();
        let artifacts = vec![
            Artifact::from_text(
                vts_text,
                "application/vnd.vtk.structured-grid+xml",
                "ace.cfd.field-vts/1",
                generator.clone(),
            ),
            Artifact::from_text(
                vtp_text,
                "application/vnd.vtk.polydata+xml",
                "ace.cfd.wall-vtp/1",
                generator,
            ),
        ];

        let stagnation_heat_flux = solution.wall.first().map_or(0.0, |sample| sample.heat_flux);
        let max_wall_pressure = solution
            .wall
            .iter()
            .map(|sample| sample.pressure)
            .fold(0.0_f64, f64::max);
        let details = serde_json::json!({
            "converged": solution.converged,
            "steps": solution.steps,
            "energy_balance": balance,
            "last_check": solution.history.last(),
        });
        if !solution.converged {
            return Ok(PluginOutput {
                values: BTreeMap::new(),
                approximate: false,
                artifacts,
                details,
                failure: Some(format!(
                    "sphere aerothermal solve did not converge within {max_steps} steps"
                )),
            });
        }

        let values = BTreeMap::from([
            (
                "stagnation_heat_flux".into(),
                Quantity::new(stagnation_heat_flux, Unit::Ratio)?,
            ),
            (
                "integrated_heating".into(),
                Quantity::new(balance.wall_power, Unit::Watt)?,
            ),
            (
                "max_wall_pressure".into(),
                Quantity::new(max_wall_pressure, Unit::Pascal)?,
            ),
            (
                "energy_closure_error".into(),
                Quantity::new(balance.closure_error, Unit::Watt)?,
            ),
            (
                "converged_steps".into(),
                Quantity::new(solution.steps as f64, Unit::Ratio)?,
            ),
        ]);
        Ok(PluginOutput {
            values,
            approximate: false,
            artifacts,
            details,
            failure: None,
        })
    }
}

fn value(inputs: &BTreeMap<String, Quantity>, port: &str) -> Result<f64, SolverError> {
    inputs
        .get(port)
        .map(|quantity| quantity.value)
        .ok_or_else(|| SolverError::Failed(format!("missing aerothermal input port {port}")))
}

fn integer_port(inputs: &BTreeMap<String, Quantity>, port: &str) -> Result<usize, SolverError> {
    let raw = value(inputs, port)?;
    if !raw.is_finite() || raw < 1.0 || (raw - raw.round()).abs() > 1e-9 {
        return Err(SolverError::Failed(format!(
            "aerothermal port {port} requires an integer value, got {raw}"
        )));
    }
    Ok(raw.round() as usize)
}

fn external(solver: &str, source: impl std::error::Error + Send + Sync + 'static) -> SolverError {
    SolverError::External {
        solver: solver.into(),
        source: Box::new(source),
    }
}

fn domain() -> ValidityDomain {
    let positive = [
        ("radius", Unit::Meter),
        ("outer_radius", Unit::Meter),
        ("freestream_density", Unit::KilogramPerCubicMeter),
        ("freestream_speed", Unit::MeterPerSecond),
        ("freestream_pressure", Unit::Pascal),
        ("wall_temperature", Unit::Kelvin),
        ("viscosity", Unit::PascalSecond),
        ("conductivity", Unit::WattPerMeterKelvin),
    ];
    let mut bounds: Vec<DomainBound> = positive
        .into_iter()
        .map(|(name, unit)| DomainBound::positive(DomainVariable::Input(name.into()), unit))
        .collect();
    bounds.push(DomainBound::closed(
        DomainVariable::Input("radial_cells".into()),
        Unit::Ratio,
        4.0,
        256.0,
    ));
    bounds.push(DomainBound::closed(
        DomainVariable::Input("angular_cells".into()),
        Unit::Ratio,
        4.0,
        256.0,
    ));
    bounds.push(DomainBound::closed(
        DomainVariable::Input("stretching".into()),
        Unit::Ratio,
        0.0,
        8.0,
    ));
    bounds.push(DomainBound::closed(
        DomainVariable::Input("max_steps".into()),
        Unit::Ratio,
        1.0,
        500_000.0,
    ));
    ValidityDomain {
        bounds,
        assumptions: vec![
            "Axisymmetric laminar calorically perfect air (gamma=1.4, R=287.05 J/(kg*K)) without swirl, chemistry, turbulence, or radiation".into(),
            "Solver additionally requires outer_radius > radius and integer cell/step counts".into(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ace_engine::Registry;

    fn sample_inputs(speed: f64, radius: f64, max_steps: f64) -> BTreeMap<String, Quantity> {
        BTreeMap::from([
            ("radius".into(), Quantity::new(radius, Unit::Meter).unwrap()),
            (
                "outer_radius".into(),
                Quantity::new(0.025, Unit::Meter).unwrap(),
            ),
            (
                "freestream_density".into(),
                Quantity::new(0.003_483_7, Unit::KilogramPerCubicMeter).unwrap(),
            ),
            (
                "freestream_speed".into(),
                Quantity::new(speed, Unit::MeterPerSecond).unwrap(),
            ),
            (
                "freestream_pressure".into(),
                Quantity::new(300.0, Unit::Pascal).unwrap(),
            ),
            (
                "wall_temperature".into(),
                Quantity::new(300.0, Unit::Kelvin).unwrap(),
            ),
            (
                "viscosity".into(),
                Quantity::new(1.8e-4, Unit::PascalSecond).unwrap(),
            ),
            (
                "conductivity".into(),
                Quantity::new(0.251_168_75, Unit::WattPerMeterKelvin).unwrap(),
            ),
            (
                "radial_cells".into(),
                Quantity::new(8.0, Unit::Ratio).unwrap(),
            ),
            (
                "angular_cells".into(),
                Quantity::new(8.0, Unit::Ratio).unwrap(),
            ),
            (
                "stretching".into(),
                Quantity::new(2.0, Unit::Ratio).unwrap(),
            ),
            (
                "max_steps".into(),
                Quantity::new(max_steps, Unit::Ratio).unwrap(),
            ),
        ])
    }

    #[test]
    fn evaluates_coarse_sphere_and_attaches_vtk_artifacts() {
        let plugin = SphereForebody::new();
        let mut registry = Registry::default();
        registry
            .register(std::sync::Arc::new(SphereForebody::new()))
            .unwrap();

        let inputs = sample_inputs(1_041.656_853_287_108_6, 0.01, 4000.0);
        plugin.spec().domain.check(&inputs, None).unwrap();
        let context = AnalysisContext {
            resources: Default::default(),
            values: &inputs,
            registry: &registry,
        };
        let output = plugin.evaluate(&inputs, &context).unwrap();
        assert!(output.failure.is_none(), "failure: {:?}", output.failure);
        assert!(output.values["stagnation_heat_flux"].value > 0.0);
        assert!(output.values["integrated_heating"].value > 0.0);
        assert!(output.values["max_wall_pressure"].value > 300.0);
        assert!(output.values["energy_closure_error"].value.abs() < 1e-6);
        assert_eq!(output.artifacts.len(), 2);
        assert_eq!(output.artifacts[0].schema, "ace.cfd.field-vts/1");
        assert_eq!(output.artifacts[1].schema, "ace.cfd.wall-vtp/1");
        for artifact in &output.artifacts {
            artifact.validate().unwrap();
        }
    }

    #[test]
    fn validity_domain_rejects_out_of_envelope_inputs() {
        let plugin = SphereForebody::new();
        let negative_speed = sample_inputs(-10.0, 0.01, 100.0);
        assert!(plugin.spec().domain.check(&negative_speed, None).is_err());

        let zero_radius = sample_inputs(500.0, 0.0, 100.0);
        assert!(plugin.spec().domain.check(&zero_radius, None).is_err());
    }
}
