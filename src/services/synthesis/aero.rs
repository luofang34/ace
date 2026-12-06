//! Geometry-coupled subsonic/transonic/supersonic aerodynamics synthesis plugin.

use std::collections::BTreeMap;

use ace_engine::{
    AnalysisContext, AnalysisPlugin, Fidelity, PluginIdentity, PluginOutput, PluginSpec,
    SolverError,
};
use ace_model::{DomainBound, DomainLimit, DomainVariable, Quantity, Unit, ValidityDomain};

use crate::models::supersonic_aero::{SupersonicAeroInput, evaluate_swept_wing_aero};

const ID: &str = "aircraft.swept_wing_aero";

const INPUTS: [(&str, Unit); 17] = [
    ("wing_area", Unit::SquareMeter),
    ("aspect_ratio", Unit::Ratio),
    ("sweep", Unit::Degree),
    ("thickness_ratio", Unit::Ratio),
    ("taper_ratio", Unit::Ratio),
    ("fuselage_length", Unit::Meter),
    ("fuselage_diameter", Unit::Meter),
    ("cruise_mach", Unit::Ratio),
    ("cruise_altitude", Unit::Meter),
    ("cruise_wing_loading", Unit::Pascal),
    ("airfoil_cl_max", Unit::Ratio),
    ("flap_delta_cl_takeoff", Unit::Ratio),
    ("flap_delta_cl_landing", Unit::Ratio),
    ("wave_drag_efficiency", Unit::Ratio),
    ("cfd_delta_cd0", Unit::Ratio),
    ("cfd_delta_cd_wave", Unit::Ratio),
    ("cfd_delta_k", Unit::Ratio),
];

const OUTPUTS: [(&str, Unit); 15] = [
    ("leading_edge_sweep", Unit::Degree),
    ("drag_divergence_mach", Unit::Ratio),
    ("cd0_subsonic", Unit::Ratio),
    ("cd_wave", Unit::Ratio),
    ("cd0_cruise", Unit::Ratio),
    ("k_subsonic", Unit::Ratio),
    ("k_cruise", Unit::Ratio),
    ("cruise_cl", Unit::Ratio),
    ("cruise_l_over_d", Unit::Ratio),
    ("subsonic_l_over_d_max", Unit::Ratio),
    ("cl_max_clean", Unit::Ratio),
    ("cl_max_takeoff", Unit::Ratio),
    ("cl_max_landing", Unit::Ratio),
    ("cruise_dynamic_pressure", Unit::Pascal),
    ("cruise_speed", Unit::MeterPerSecond),
];

/// Geometry-coupled transonic and supersonic conceptual aerodynamic model.
pub(super) struct SweptWingAero {
    spec: PluginSpec,
}

impl SweptWingAero {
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

impl AnalysisPlugin for SweptWingAero {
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
        let aero_input = SupersonicAeroInput {
            wing_area_m2: port("wing_area")?,
            aspect_ratio: port("aspect_ratio")?,
            sweep_deg: port("sweep")?,
            thickness_ratio: port("thickness_ratio")?,
            taper_ratio: port("taper_ratio")?,
            fuselage_length_m: port("fuselage_length")?,
            fuselage_diameter_m: port("fuselage_diameter")?,
            cruise_mach: port("cruise_mach")?,
            cruise_altitude_m: port("cruise_altitude")?,
            cruise_wing_loading_pa: port("cruise_wing_loading")?,
            airfoil_cl_max: port("airfoil_cl_max")?,
            flap_delta_cl_takeoff: port("flap_delta_cl_takeoff")?,
            flap_delta_cl_landing: port("flap_delta_cl_landing")?,
            wave_drag_efficiency: port("wave_drag_efficiency")?,
            cfd_delta_cd0: port("cfd_delta_cd0")?,
            cfd_delta_cd_wave: port("cfd_delta_cd_wave")?,
            cfd_delta_k: port("cfd_delta_k")?,
        };
        let result =
            evaluate_swept_wing_aero(&aero_input).map_err(|source| SolverError::External {
                solver: ID.into(),
                source: Box::new(source),
            })?;
        let raw_values = [
            result.leading_edge_sweep_deg,
            result.drag_divergence_mach,
            result.cd0_subsonic,
            result.cd_wave,
            result.cd0_cruise,
            result.k_subsonic,
            result.k_cruise,
            result.cruise_cl,
            result.cruise_l_over_d,
            result.subsonic_l_over_d_max,
            result.cl_max_clean,
            result.cl_max_takeoff,
            result.cl_max_landing,
            result.cruise_dynamic_pressure_pa,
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
                "leading_edge_sweep_deg": result.leading_edge_sweep_deg,
                "drag_divergence_mach": result.drag_divergence_mach,
                "cd0_subsonic": result.cd0_subsonic,
                "cd_wave": result.cd_wave,
                "cruise_l_over_d": result.cruise_l_over_d,
            }),
            failure: None,
        })
    }
}

fn domain() -> ValidityDomain {
    let mut bounds = Vec::new();
    for (name, unit) in [
        ("wing_area", Unit::SquareMeter),
        ("aspect_ratio", Unit::Ratio),
        ("thickness_ratio", Unit::Ratio),
        ("taper_ratio", Unit::Ratio),
        ("fuselage_length", Unit::Meter),
        ("fuselage_diameter", Unit::Meter),
        ("cruise_mach", Unit::Ratio),
        ("cruise_wing_loading", Unit::Pascal),
        ("airfoil_cl_max", Unit::Ratio),
        ("wave_drag_efficiency", Unit::Ratio),
    ] {
        bounds.push(DomainBound::positive(
            DomainVariable::Input(name.into()),
            unit,
        ));
    }
    bounds.push(DomainBound::closed(
        DomainVariable::Input("sweep".into()),
        Unit::Degree,
        0.0,
        75.0,
    ));
    for name in ["flap_delta_cl_takeoff", "flap_delta_cl_landing"] {
        bounds.push(DomainBound {
            variable: DomainVariable::Input(name.into()),
            unit: Unit::Ratio,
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
            "Prandtl-Schlichting turbulent skin friction with Korn transonic drag-divergence and Sears-Haack/swept-wing wave drag".into(),
            "Accepts additive CFD calibration offsets (cfd_delta_cd0, cfd_delta_cd_wave, cfd_delta_k)".into(),
        ],
    }
}
