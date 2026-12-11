//! Five-segment Breguet mission fuel sizing synthesis plugin.

use std::collections::BTreeMap;

use ace_engine::{
    AnalysisContext, AnalysisPlugin, Fidelity, PluginIdentity, PluginOutput, PluginSpec,
    SolverError,
};
use ace_model::{DomainBound, DomainLimit, DomainVariable, Quantity, Unit, ValidityDomain};

use crate::models::supersonic_mission::{SupersonicMissionInput, evaluate_supersonic_mission};

const ID: &str = "aircraft.breguet_mission_fuel";

const INPUTS: [(&str, Unit); 13] = [
    ("mtow", Unit::Kilogram),
    ("cruise_range", Unit::Meter),
    ("cruise_mach", Unit::Ratio),
    ("cruise_altitude", Unit::Meter),
    ("cruise_l_over_d", Unit::Ratio),
    ("subsonic_l_over_d_max", Unit::Ratio),
    ("cruise_tsfc", Unit::KilogramPerNewtonSecond),
    ("reserve_tsfc", Unit::KilogramPerNewtonSecond),
    ("reserve_loiter_time", Unit::Second),
    ("takeoff_weight_fraction", Unit::Ratio),
    ("climb_weight_fraction", Unit::Ratio),
    ("descent_landing_weight_fraction", Unit::Ratio),
    ("trapped_fuel_fraction", Unit::Ratio),
];

const OUTPUTS: [(&str, Unit); 5] = [
    ("fuel_mass", Unit::Kilogram),
    ("fuel_fraction", Unit::Ratio),
    ("cruise_weight_fraction", Unit::Ratio),
    ("landing_weight_fraction", Unit::Ratio),
    ("cruise_speed", Unit::MeterPerSecond),
];

/// Conceptual Breguet mission fuel fraction and phase weight-fraction synthesis plugin.
pub(super) struct BreguetMissionFuel {
    spec: PluginSpec,
}

impl BreguetMissionFuel {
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

impl AnalysisPlugin for BreguetMissionFuel {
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
        let mission_input = SupersonicMissionInput {
            mtow_kg: port("mtow")?,
            cruise_range_m: port("cruise_range")?,
            cruise_mach: port("cruise_mach")?,
            cruise_altitude_m: port("cruise_altitude")?,
            cruise_l_over_d: port("cruise_l_over_d")?,
            subsonic_l_over_d_max: port("subsonic_l_over_d_max")?,
            cruise_tsfc_kg_n_s: port("cruise_tsfc")?,
            reserve_tsfc_kg_n_s: port("reserve_tsfc")?,
            reserve_loiter_time_s: port("reserve_loiter_time")?,
            takeoff_weight_fraction: port("takeoff_weight_fraction")?,
            climb_weight_fraction: port("climb_weight_fraction")?,
            descent_landing_weight_fraction: port("descent_landing_weight_fraction")?,
            trapped_fuel_fraction: port("trapped_fuel_fraction")?,
        };
        let result = evaluate_supersonic_mission(&mission_input).map_err(|source| {
            SolverError::External {
                solver: ID.into(),
                source: Box::new(source),
            }
        })?;
        let raw_values = [
            result.fuel_mass_kg,
            result.fuel_fraction,
            result.cruise_weight_fraction,
            result.landing_weight_fraction,
            result.cruise_speed_m_s,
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
                "fuel_mass_kg": result.fuel_mass_kg,
                "fuel_fraction": result.fuel_fraction,
                "cruise_weight_fraction": result.cruise_weight_fraction,
                "landing_weight_fraction": result.landing_weight_fraction,
            }),
            failure: None,
        })
    }
}

fn domain() -> ValidityDomain {
    let mut bounds = Vec::new();
    for (name, unit) in [
        ("mtow", Unit::Kilogram),
        ("cruise_mach", Unit::Ratio),
        ("cruise_l_over_d", Unit::Ratio),
        ("subsonic_l_over_d_max", Unit::Ratio),
        ("cruise_tsfc", Unit::KilogramPerNewtonSecond),
        ("reserve_tsfc", Unit::KilogramPerNewtonSecond),
        ("takeoff_weight_fraction", Unit::Ratio),
        ("climb_weight_fraction", Unit::Ratio),
        ("descent_landing_weight_fraction", Unit::Ratio),
    ] {
        bounds.push(DomainBound::positive(
            DomainVariable::Input(name.into()),
            unit,
        ));
    }
    for (name, unit) in [
        ("cruise_range", Unit::Meter),
        ("reserve_loiter_time", Unit::Second),
        ("trapped_fuel_fraction", Unit::Ratio),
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
            "Constant-speed/altitude Breguet cruise and best-subsonic-L/D loiter reserve segments"
                .into(),
        ],
    }
}
