//! Multi-mode Mach 0–8 RDE-RBCC spaceplane ascent trajectory & propellant closure plugin.

use std::collections::BTreeMap;

use ace_engine::{
    AnalysisContext, AnalysisPlugin, Fidelity, PluginIdentity, PluginOutput, PluginSpec,
    SolverError,
};
use ace_model::{DomainBound, DomainVariable, Quantity, Unit, ValidityDomain};

use crate::models::rde_spaceplane::{RdeAscentInput, RdePropulsionPointInput, evaluate_rde_ascent};

const ID: &str = "mission.rde_spaceplane_ascent";

const INPUTS: [(&str, Unit); 26] = [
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
    ("equivalence_ratio", Unit::Ratio),
    ("structure_dry_mass", Unit::Kilogram),
    ("payload_mass", Unit::Kilogram),
    ("planform_area", Unit::SquareMeter),
    ("ascent_l_over_d", Unit::Ratio),
    ("ejector_cutoff_mach", Unit::Ratio),
    ("rocket_transition_mach", Unit::Ratio),
    ("target_delta_v", Unit::MeterPerSecond),
    ("engine_count", Unit::Ratio),
];

const OUTPUTS: [(&str, Unit); 9] = [
    ("gtow", Unit::Kilogram),
    ("lh2_mass", Unit::Kilogram),
    ("lox_mass", Unit::Kilogram),
    ("propellant_fraction", Unit::Ratio),
    ("min_isolator_unstart_margin", Unit::Ratio),
    ("max_regen_cooling_ratio", Unit::Ratio),
    ("effective_ascent_isp", Unit::Second),
    ("payload_margin", Unit::Kilogram),
    ("closure_feasible", Unit::Ratio),
];

/// Conceptual RBCC RDE ascent propellant-fraction, cooling, and isolator unstart closure plugin.
pub(super) struct RdeSpaceplaneAscent {
    spec: PluginSpec,
}

impl RdeSpaceplaneAscent {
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

impl AnalysisPlugin for RdeSpaceplaneAscent {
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
        let engine = RdePropulsionPointInput {
            altitude_m: 18_000.0,
            mach: port("design_mach")?,
            angle_of_attack_deg: 4.0,
            mode_select: 0.0,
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
        let ascent_input = RdeAscentInput {
            engine,
            structure_dry_mass_kg: port("structure_dry_mass")?,
            payload_mass_kg: port("payload_mass")?,
            planform_area_m2: port("planform_area")?,
            ascent_l_over_d: port("ascent_l_over_d")?,
            ejector_cutoff_mach: port("ejector_cutoff_mach")?,
            rocket_transition_mach: port("rocket_transition_mach")?,
            target_delta_v_m_s: port("target_delta_v")?,
            engine_count: port("engine_count")?,
        };
        let res = evaluate_rde_ascent(&ascent_input).map_err(|source| SolverError::External {
            solver: ID.into(),
            source: Box::new(source),
        })?;
        let raw_values = [
            res.gtow_kg,
            res.lh2_mass_kg,
            res.lox_mass_kg,
            res.propellant_fraction,
            res.min_isolator_unstart_margin,
            res.max_regen_cooling_ratio,
            res.effective_ascent_isp_s,
            res.payload_margin_kg,
            res.closure_feasible,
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
                "gtow_kg": res.gtow_kg,
                "propellant_fraction": res.propellant_fraction,
                "min_isolator_unstart_margin": res.min_isolator_unstart_margin,
                "max_regen_cooling_ratio": res.max_regen_cooling_ratio,
            }),
            failure: None,
        })
    }
}

fn domain() -> ValidityDomain {
    ValidityDomain {
        bounds: vec![DomainBound::positive(
            DomainVariable::Input("target_delta_v".into()),
            Unit::MeterPerSecond,
        )],
        assumptions: vec![
            "Three-phase RBCC ascent integration (Ejector -> Airbreathing RDE -> Closed Rocket RDE)"
                .into(),
        ],
    }
}
