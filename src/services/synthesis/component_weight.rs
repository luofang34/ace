//! Geometry-coupled Raymer Ch. 15 conceptual component empty-weight buildup plugin.

use std::collections::BTreeMap;

use ace_engine::{
    AnalysisContext, AnalysisPlugin, Fidelity, PluginIdentity, PluginOutput, PluginSpec,
    SolverError,
};
use ace_model::{DomainBound, DomainLimit, DomainVariable, Quantity, Unit, ValidityDomain};

use crate::models::component_weight::{ComponentWeightInput, evaluate_component_weight};

const ID: &str = "aircraft.component_weight";

const INPUTS: [(&str, Unit); 15] = [
    ("mtow", Unit::Kilogram),
    ("wing_area", Unit::SquareMeter),
    ("aspect_ratio", Unit::Ratio),
    ("sweep", Unit::Degree),
    ("thickness_ratio", Unit::Ratio),
    ("taper_ratio", Unit::Ratio),
    ("fuselage_length", Unit::Meter),
    ("fuselage_diameter", Unit::Meter),
    ("required_sea_level_thrust", Unit::Newton),
    ("engine_count", Unit::Ratio),
    ("fuel_mass", Unit::Kilogram),
    ("payload_mass", Unit::Kilogram),
    ("passenger_count", Unit::Ratio),
    ("ultimate_load_factor", Unit::Ratio),
    ("composite_factor", Unit::Ratio),
];

const OUTPUTS: [(&str, Unit); 11] = [
    ("wing_mass", Unit::Kilogram),
    ("fuselage_mass", Unit::Kilogram),
    ("tail_mass", Unit::Kilogram),
    ("gear_mass", Unit::Kilogram),
    ("propulsion_mass", Unit::Kilogram),
    ("systems_mass", Unit::Kilogram),
    ("operating_empty_mass", Unit::Kilogram),
    ("empty_weight_fraction", Unit::Ratio),
    ("mtow", Unit::Kilogram),
    ("residual", Unit::Kilogram),
    ("closure_feasible", Unit::Ratio),
];

/// Raymer Ch. 15 conceptual component empty-weight buildup coupled to wing geometry and thrust.
pub(super) struct ComponentWeight {
    spec: PluginSpec,
}

impl ComponentWeight {
    pub fn new() -> Self {
        Self {
            spec: PluginSpec {
                mode: ace_model::AnalysisMode::Scalar,
                domain: domain(),
                identity: PluginIdentity {
                    id: ID.into(),
                    version: "1".into(),
                    fidelity: Fidelity::Conceptual,
                    code_revision: ace_engine::implementation_identity().digest,
                },
                inputs: INPUTS
                    .iter()
                    .map(|(name, unit)| ((*name).into(), (*unit).into()))
                    .collect(),
                outputs: OUTPUTS
                    .iter()
                    .map(|(name, unit)| ((*name).into(), (*unit).into()))
                    .collect(),
            },
        }
    }
}

impl AnalysisPlugin for ComponentWeight {
    fn spec(&self) -> &PluginSpec {
        &self.spec
    }

    fn evaluate(
        &self,
        inputs: &BTreeMap<String, Quantity>,
        _: &AnalysisContext<'_>,
    ) -> Result<PluginOutput, SolverError> {
        let port = |name: &str| {
            inputs
                .get(name)
                .map(|quantity| quantity.value)
                .ok_or_else(|| SolverError::Failed(format!("{ID} is missing input {name}")))
        };
        let engine_count_raw = port("engine_count")?;
        let passenger_count_raw = port("passenger_count")?;
        if engine_count_raw < 1.0 || engine_count_raw.fract().abs() > 1.0e-6 {
            return Err(SolverError::Failed(format!(
                "{ID} requires integer engine_count >= 1, got {engine_count_raw}"
            )));
        }
        if passenger_count_raw < 0.0 || passenger_count_raw.fract().abs() > 1.0e-6 {
            return Err(SolverError::Failed(format!(
                "{ID} requires non-negative integer passenger_count, got {passenger_count_raw}"
            )));
        }
        let weight_input = ComponentWeightInput {
            mtow_kg: port("mtow")?,
            wing_area_m2: port("wing_area")?,
            aspect_ratio: port("aspect_ratio")?,
            sweep_deg: port("sweep")?,
            thickness_ratio: port("thickness_ratio")?,
            taper_ratio: port("taper_ratio")?,
            fuselage_length_m: port("fuselage_length")?,
            fuselage_diameter_m: port("fuselage_diameter")?,
            required_sea_level_thrust_n: port("required_sea_level_thrust")?,
            engine_count: engine_count_raw.round() as u32,
            fuel_mass_kg: port("fuel_mass")?,
            payload_mass_kg: port("payload_mass")?,
            passenger_count: passenger_count_raw.round() as u32,
            ultimate_load_factor: port("ultimate_load_factor")?,
            composite_factor: port("composite_factor")?,
        };
        let result =
            evaluate_component_weight(&weight_input).map_err(|source| SolverError::External {
                solver: ID.into(),
                source: Box::new(source),
            })?;
        let raw_values = [
            result.wing_mass_kg,
            result.fuselage_mass_kg,
            result.tail_mass_kg,
            result.gear_mass_kg,
            result.propulsion_mass_kg,
            result.systems_mass_kg,
            result.operating_empty_mass_kg,
            result.empty_weight_fraction,
            result.mtow_kg,
            result.residual_kg,
            if result.closure_feasible { 1.0 } else { 0.0 },
        ];
        let values = OUTPUTS
            .iter()
            .zip(raw_values)
            .map(|((name, unit), value)| Ok(((*name).to_owned(), Quantity::new(value, *unit)?)))
            .collect::<Result<BTreeMap<_, _>, SolverError>>()?;
        Ok(PluginOutput {
            values,
            approximate: true,
            artifacts: Vec::new(),
            details: serde_json::json!({
                "wing_mass_kg": result.wing_mass_kg,
                "fuselage_mass_kg": result.fuselage_mass_kg,
                "tail_mass_kg": result.tail_mass_kg,
                "gear_mass_kg": result.gear_mass_kg,
                "propulsion_mass_kg": result.propulsion_mass_kg,
                "systems_mass_kg": result.systems_mass_kg,
                "operating_empty_mass_kg": result.operating_empty_mass_kg,
                "closure_feasible": result.closure_feasible,
            }),
            failure: None,
        })
    }
}

fn domain() -> ValidityDomain {
    let mut bounds = Vec::new();
    for (name, unit) in [
        ("mtow", Unit::Kilogram),
        ("wing_area", Unit::SquareMeter),
        ("aspect_ratio", Unit::Ratio),
        ("thickness_ratio", Unit::Ratio),
        ("taper_ratio", Unit::Ratio),
        ("fuselage_length", Unit::Meter),
        ("fuselage_diameter", Unit::Meter),
        ("required_sea_level_thrust", Unit::Newton),
        ("engine_count", Unit::Ratio),
        ("ultimate_load_factor", Unit::Ratio),
        ("composite_factor", Unit::Ratio),
    ] {
        bounds.push(DomainBound::positive(
            DomainVariable::Input(name.into()),
            unit,
        ));
    }
    for (name, unit) in [
        ("fuel_mass", Unit::Kilogram),
        ("payload_mass", Unit::Kilogram),
        ("passenger_count", Unit::Ratio),
    ] {
        bounds.push(DomainBound {
            variable: DomainVariable::Input(name.into()),
            unit,
            lower: Some(DomainLimit {
                value: 0.0,
                inclusive: true,
            }),
            upper: None,
            required: true,
        });
    }
    bounds.push(DomainBound::closed(
        DomainVariable::Input("sweep".into()),
        Unit::Degree,
        0.0,
        75.0,
    ));
    ValidityDomain {
        bounds,
        assumptions: vec![
            "Raymer Ch. 15 statistical transport/supersonic component empty-weight buildup converted to SI".into(),
        ],
    }
}
