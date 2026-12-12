//! Steady operating-point Rotating Detonation Engine (RDE-RBCC) synthesis plugin.

use std::collections::BTreeMap;

use ace_engine::{
    AnalysisContext, AnalysisPlugin, Fidelity, PluginIdentity, PluginOutput, PluginSpec,
    SolverError,
};
use ace_model::{DomainBound, DomainLimit, DomainVariable, Quantity, Unit, ValidityDomain};

use crate::models::rde_spaceplane::{RdePropulsionPointInput, evaluate_rde_point};

const ID: &str = "propulsion.rde_rbcc";

const INPUTS: [(&str, Unit); 22] = [
    ("altitude", Unit::Meter),
    ("mach", Unit::Ratio),
    ("angle_of_attack", Unit::Degree),
    ("mode_select", Unit::Ratio),
    ("equivalence_ratio", Unit::Ratio),
    ("capture_area", Unit::SquareMeter),
    ("design_mach", Unit::Ratio),
    ("min_start_mach", Unit::Ratio),
    ("isolator_l_over_h", Unit::Ratio),
    ("aoa_limit", Unit::Degree),
    ("spillage_drag_coeff", Unit::Ratio),
    ("annulus_area", Unit::SquareMeter),
    ("nozzle_area_ratio", Unit::Ratio),
    ("eap_gain_coeff", Unit::Ratio),
    ("combustion_efficiency", Unit::Ratio),
    ("isolator_unstart_factor", Unit::Ratio),
    ("wall_area", Unit::SquareMeter),
    ("wall_stanton", Unit::Ratio),
    ("ejector_rocket_thrust", Unit::Newton),
    ("rocket_isp_vac", Unit::Second),
    ("rocket_isp_sl", Unit::Second),
    ("rocket_o_f_ratio", Unit::Ratio),
];

const OUTPUTS: [(&str, Unit); 9] = [
    ("net_thrust", Unit::Newton),
    ("specific_impulse", Unit::Second),
    ("fuel_flow", Unit::KilogramPerSecond),
    ("oxidizer_flow", Unit::KilogramPerSecond),
    ("eap_gain_ratio", Unit::Ratio),
    ("isolator_unstart_margin", Unit::Ratio),
    ("wall_heat_flux", Unit::WattPerSquareMeter),
    ("regen_cooling_ratio", Unit::Ratio),
    ("mode_code", Unit::Ratio),
];

/// Conceptual Rotating Detonation Engine RBCC point-performance plugin backed by
/// `mbd-systems::propulsion::evaluate_rde_rbcc_point` and NASA-7 chemistry.
pub(super) struct RdeRbccPropulsion {
    spec: PluginSpec,
}

impl RdeRbccPropulsion {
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

impl AnalysisPlugin for RdeRbccPropulsion {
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
        let input = RdePropulsionPointInput {
            altitude_m: port("altitude")?,
            mach: port("mach")?,
            angle_of_attack_deg: port("angle_of_attack")?,
            mode_select: port("mode_select")?,
            equivalence_ratio: port("equivalence_ratio")?,
            capture_area_m2: port("capture_area")?,
            design_mach: port("design_mach")?,
            min_start_mach: port("min_start_mach")?,
            isolator_l_over_h: port("isolator_l_over_h")?,
            aoa_limit_deg: port("aoa_limit")?,
            spillage_drag_coeff: port("spillage_drag_coeff")?,
            annulus_area_m2: port("annulus_area")?,
            nozzle_area_ratio: port("nozzle_area_ratio")?,
            eap_gain_coeff: port("eap_gain_coeff")?,
            combustion_efficiency: port("combustion_efficiency")?,
            isolator_unstart_factor: port("isolator_unstart_factor")?,
            wall_area_m2: port("wall_area")?,
            wall_stanton: port("wall_stanton")?,
            ejector_rocket_thrust_n: port("ejector_rocket_thrust")?,
            rocket_isp_vac_s: port("rocket_isp_vac")?,
            rocket_isp_sl_s: port("rocket_isp_sl")?,
            rocket_o_f_ratio: port("rocket_o_f_ratio")?,
        };
        let res = evaluate_rde_point(&input).map_err(|source| SolverError::External {
            solver: ID.into(),
            source: Box::new(source),
        })?;
        let raw_values = [
            res.net_thrust_n,
            res.specific_impulse_s,
            res.fuel_flow_kg_s,
            res.oxidizer_flow_kg_s,
            res.eap_gain_ratio,
            res.isolator_unstart_margin,
            res.wall_heat_flux_w_m2,
            res.regen_cooling_ratio,
            res.mode_code,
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
                "eap_gain_ratio": res.eap_gain_ratio,
                "isolator_unstart_margin": res.isolator_unstart_margin,
                "regen_cooling_ratio": res.regen_cooling_ratio,
                "mode_code": res.mode_code,
            }),
            failure: None,
        })
    }
}

fn domain() -> ValidityDomain {
    ValidityDomain {
        bounds: vec![
            DomainBound {
                variable: DomainVariable::Input("mach".into()),
                unit: Unit::Ratio,
                lower: Some(DomainLimit {
                    value: 0.0,
                    inclusive: true,
                }),
                upper: Some(DomainLimit {
                    value: 12.0,
                    inclusive: true,
                }),
                required: true,
            },
            DomainBound {
                variable: DomainVariable::Input("altitude".into()),
                unit: Unit::Meter,
                lower: Some(DomainLimit {
                    value: 0.0,
                    inclusive: true,
                }),
                upper: Some(DomainLimit {
                    value: 85_000.0,
                    inclusive: true,
                }),
                required: true,
            },
        ],
        assumptions: vec![
            "ISA 1976 atmosphere + NASA-7 H2/air Kaemming-Paxson EAP & Waltrup-Billig unstart model"
                .into(),
        ],
    }
}
