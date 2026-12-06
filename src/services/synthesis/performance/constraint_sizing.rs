//! Raymer Ch. 5 altitude/Mach-lapsed constraint sizing and auto-corner solver plugin.

use std::collections::BTreeMap;

use ace_engine::{
    AnalysisContext, AnalysisPlugin, Fidelity, PluginIdentity, PluginOutput, PluginSpec,
    SolverError,
};
use ace_model::{DomainBound, DomainLimit, DomainVariable, Quantity, Unit, ValidityDomain};

use crate::models::constraints::corner::{ConstraintSizingInput, solve_constraint_sizing};

const ID: &str = "aircraft.constraint_sizing";

const INPUTS: [(&str, Unit); 24] = [
    ("mtow", Unit::Kilogram),
    ("aspect_ratio", Unit::Ratio),
    ("engine_count", Unit::Ratio),
    ("bypass_ratio", Unit::Ratio),
    ("installation_factor", Unit::Ratio),
    ("cruise_mach", Unit::Ratio),
    ("cruise_altitude", Unit::Meter),
    ("cruise_weight_fraction", Unit::Ratio),
    ("landing_weight_fraction", Unit::Ratio),
    ("cd0_cruise", Unit::Ratio),
    ("cd0_subsonic", Unit::Ratio),
    ("k_cruise", Unit::Ratio),
    ("k_subsonic", Unit::Ratio),
    ("cl_max_takeoff", Unit::Ratio),
    ("cl_max_landing", Unit::Ratio),
    ("field_elevation", Unit::Meter),
    ("takeoff_distance_limit", Unit::Meter),
    ("landing_distance_limit", Unit::Meter),
    ("landing_stall_speed_limit", Unit::MeterPerSecond),
    ("oei_climb_gradient", Unit::Ratio),
    ("wing_loading_minimum", Unit::Pascal),
    ("wing_loading_maximum", Unit::Pascal),
    ("thrust_margin_factor", Unit::Ratio),
    ("wing_loading_margin_factor", Unit::Ratio),
];

const OUTPUTS: [(&str, Unit); 10] = [
    ("design_wing_loading", Unit::Pascal),
    ("cruise_wing_loading", Unit::Pascal),
    ("design_thrust_to_weight", Unit::Ratio),
    ("wing_area", Unit::SquareMeter),
    ("wing_span", Unit::Meter),
    ("required_sea_level_thrust", Unit::Newton),
    ("stall_wing_loading_limit", Unit::Pascal),
    ("cruise_thrust_lapse", Unit::Ratio),
    ("takeoff_thrust_lapse", Unit::Ratio),
    ("feasible", Unit::Ratio),
];

/// Altitude/Mach-lapsed Raymer Ch. 5 constraint sizing and feasible-corner selection.
pub(in crate::services::synthesis) struct ConstraintSizing {
    spec: PluginSpec,
}

impl ConstraintSizing {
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

impl AnalysisPlugin for ConstraintSizing {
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
        if engine_count_raw < 1.0 || engine_count_raw.fract().abs() > 1.0e-6 {
            return Err(SolverError::Failed(format!(
                "{ID} requires an integer engine_count >= 1, got {engine_count_raw}"
            )));
        }
        let sizing_input = ConstraintSizingInput {
            mtow_kg: port("mtow")?,
            aspect_ratio: port("aspect_ratio")?,
            engine_count: engine_count_raw.round() as u32,
            bypass_ratio: port("bypass_ratio")?,
            installation_factor: port("installation_factor")?,
            cruise_mach: port("cruise_mach")?,
            cruise_altitude_m: port("cruise_altitude")?,
            cruise_weight_fraction: port("cruise_weight_fraction")?,
            landing_weight_fraction: port("landing_weight_fraction")?,
            cd0_cruise: port("cd0_cruise")?,
            cd0_subsonic: port("cd0_subsonic")?,
            k_cruise: port("k_cruise")?,
            k_subsonic: port("k_subsonic")?,
            cl_max_takeoff: port("cl_max_takeoff")?,
            cl_max_landing: port("cl_max_landing")?,
            field_elevation_m: port("field_elevation")?,
            takeoff_distance_limit_m: port("takeoff_distance_limit")?,
            landing_distance_limit_m: port("landing_distance_limit")?,
            landing_stall_speed_limit_m_s: port("landing_stall_speed_limit")?,
            oei_climb_gradient: port("oei_climb_gradient")?,
            wing_loading_min_pa: port("wing_loading_minimum")?,
            wing_loading_max_pa: port("wing_loading_maximum")?,
            thrust_margin_factor: port("thrust_margin_factor")?,
            wing_loading_margin_factor: port("wing_loading_margin_factor")?,
        };
        let result =
            solve_constraint_sizing(&sizing_input).map_err(|source| SolverError::External {
                solver: ID.into(),
                source: Box::new(source),
            })?;
        let corner = result.corner;
        let raw_values = [
            corner.design_wing_loading_pa,
            corner.cruise_wing_loading_pa,
            corner.design_thrust_to_weight,
            corner.wing_area_m2,
            corner.wing_span_m,
            corner.required_sea_level_thrust_n,
            corner.stall_wing_loading_limit_pa,
            corner.cruise_thrust_lapse,
            corner.takeoff_thrust_lapse,
            if corner.feasible { 1.0 } else { 0.0 },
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
                "diagram": result.diagram,
                "corner": {
                    "design_wing_loading_pa": corner.design_wing_loading_pa,
                    "design_thrust_to_weight": corner.design_thrust_to_weight,
                    "wing_area_m2": corner.wing_area_m2,
                    "wing_span_m": corner.wing_span_m,
                    "required_sea_level_thrust_n": corner.required_sea_level_thrust_n,
                    "stall_wing_loading_limit_pa": corner.stall_wing_loading_limit_pa,
                    "feasible": corner.feasible,
                }
            }),
            failure: None,
        })
    }
}

fn domain() -> ValidityDomain {
    let mut bounds = Vec::new();
    for (name, unit) in [
        ("mtow", Unit::Kilogram),
        ("aspect_ratio", Unit::Ratio),
        ("engine_count", Unit::Ratio),
        ("installation_factor", Unit::Ratio),
        ("cruise_mach", Unit::Ratio),
        ("cruise_weight_fraction", Unit::Ratio),
        ("landing_weight_fraction", Unit::Ratio),
        ("cd0_cruise", Unit::Ratio),
        ("cd0_subsonic", Unit::Ratio),
        ("k_cruise", Unit::Ratio),
        ("k_subsonic", Unit::Ratio),
        ("cl_max_takeoff", Unit::Ratio),
        ("cl_max_landing", Unit::Ratio),
        ("takeoff_distance_limit", Unit::Meter),
        ("landing_distance_limit", Unit::Meter),
        ("landing_stall_speed_limit", Unit::MeterPerSecond),
        ("wing_loading_minimum", Unit::Pascal),
        ("wing_loading_maximum", Unit::Pascal),
        ("thrust_margin_factor", Unit::Ratio),
        ("wing_loading_margin_factor", Unit::Ratio),
    ] {
        bounds.push(DomainBound::positive(
            DomainVariable::Input(name.into()),
            unit,
        ));
    }
    for (name, unit) in [
        ("bypass_ratio", Unit::Ratio),
        ("oei_climb_gradient", Unit::Ratio),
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
    ValidityDomain {
        bounds,
        assumptions: vec![
            "Raymer Ch. 5 constraint diagram evaluated with ISA thrust lapse at takeoff and design cruise conditions".into(),
            "Selects the minimum sea-level T/W feasible corner, breaking ties to the highest feasible wing loading (smallest wing)".into(),
        ],
    }
}
