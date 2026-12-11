//! Altitude- and Mach-lapsed Raymer Ch. 5 constraint sizing and feasible-corner solver.

use std::collections::BTreeMap;

use crate::domain::diagnostic::{AexError, AexResult, Diagnostic};
use crate::domain::quantity::GRAVITY_M_S2;
use crate::domain::result::{ConstraintResult, ModelMetadata};
use crate::domain::warning::WarningCode;
use crate::models::atmosphere::Isa1976;

const DIAGRAM_SAMPLES: usize = 81;
const CORNER_SEARCH_SAMPLES: usize = 241;
const REFINEMENT_ITERATIONS: usize = 36;
const STANDARD_SEA_LEVEL_PRESSURE_PA: f64 = 101_325.0;
const STANDARD_SEA_LEVEL_TEMP_K: f64 = 288.15;
const STANDARD_SEA_LEVEL_DENSITY_KG_M3: f64 = 1.225;
const TAKEOFF_DISTANCE_SI_FACTOR: f64 = 0.238_72;
const TAKEOFF_CL2_DIVISOR: f64 = 1.44;
const OEI_SECOND_SEGMENT_FLAP_DRAG: f64 = 0.015;
const CORNER_TIE_TOLERANCE: f64 = 1.0e-4;

/// Inputs required to evaluate altitude/Mach-lapsed Raymer Ch. 5 constraints and size the corner.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConstraintSizingInput {
    /// Current maximum takeoff mass estimate in kilograms.
    pub(crate) mtow_kg: f64,
    /// Wing aspect ratio $b^2 / S$.
    pub(crate) aspect_ratio: f64,
    /// Number of propulsion engines.
    pub(crate) engine_count: u32,
    /// Engine bypass ratio used for Mach/altitude thrust lapse.
    pub(crate) bypass_ratio: f64,
    /// Propulsion installation recovery factor $(1 - \text{loss})$.
    pub(crate) installation_factor: f64,
    /// Design cruise Mach number.
    pub(crate) cruise_mach: f64,
    /// Design cruise altitude in metres.
    pub(crate) cruise_altitude_m: f64,
    /// Cruise weight fraction $W_{\text{cruise}} / W_0$.
    pub(crate) cruise_weight_fraction: f64,
    /// Landing weight fraction $W_{\text{land}} / W_0$.
    pub(crate) landing_weight_fraction: f64,
    /// Total cruise zero-lift drag coefficient $C_{D0,\text{cruise}}$.
    pub(crate) cd0_cruise: f64,
    /// Subsonic clean zero-lift drag coefficient $C_{D0,\text{sub}}$.
    pub(crate) cd0_subsonic: f64,
    /// Cruise induced-drag factor $K_{\text{cruise}}$.
    pub(crate) k_cruise: f64,
    /// Subsonic induced-drag factor $K_{\text{sub}}$.
    pub(crate) k_subsonic: f64,
    /// Swept takeoff maximum lift coefficient $C_{L,\max,\text{TO}}$.
    pub(crate) cl_max_takeoff: f64,
    /// Swept landing maximum lift coefficient $C_{L,\max,\text{LDG}}$.
    pub(crate) cl_max_landing: f64,
    /// Field elevation in metres for takeoff, OEI climb, and landing checks.
    pub(crate) field_elevation_m: f64,
    /// Maximum balanced takeoff field length in metres.
    pub(crate) takeoff_distance_limit_m: f64,
    /// Maximum landing field length in metres.
    pub(crate) landing_distance_limit_m: f64,
    /// Maximum allowable landing stall speed in metres per second.
    pub(crate) landing_stall_speed_limit_m_s: f64,
    /// Minimum required OEI second-segment climb gradient ($\sin \gamma$).
    pub(crate) oei_climb_gradient: f64,
    /// Lower wing-loading bound in pascals for the search and chart.
    pub(crate) wing_loading_min_pa: f64,
    /// Upper wing-loading bound in pascals for the search and chart.
    pub(crate) wing_loading_max_pa: f64,
    /// Multiplicative safety margin applied to required sea-level $T/W$.
    pub(crate) thrust_margin_factor: f64,
    /// Multiplicative conservatism factor ($\le 1$) applied to selected $W/S$.
    pub(crate) wing_loading_margin_factor: f64,
}

/// Optimal feasible corner point and resulting vehicle wing/engine sizing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DesignCorner {
    /// Selected sea-level takeoff wing loading $W_0 / S$ in pascals.
    pub(crate) design_wing_loading_pa: f64,
    /// Mid-cruise wing loading $\beta_c W_0 / S$ in pascals.
    pub(crate) cruise_wing_loading_pa: f64,
    /// Selected sea-level static thrust-to-weight ratio $T_{\text{SL}} / W_0$.
    pub(crate) design_thrust_to_weight: f64,
    /// Sized wing reference area $S$ in square metres.
    pub(crate) wing_area_m2: f64,
    /// Sized wing span $b = \sqrt{AR \cdot S}$ in metres.
    pub(crate) wing_span_m: f64,
    /// Required total sea-level static installed thrust in newtons.
    pub(crate) required_sea_level_thrust_n: f64,
    /// Landing-constrained maximum wing loading $(W_0 / S)_{\max}$ in pascals.
    pub(crate) stall_wing_loading_limit_pa: f64,
    /// Altitude/Mach thrust lapse ratio at design cruise $\alpha_c$.
    pub(crate) cruise_thrust_lapse: f64,
    /// Altitude/Mach thrust lapse ratio at takeoff $\alpha_{\text{TO}}$.
    pub(crate) takeoff_thrust_lapse: f64,
    /// `true` when the feasible $(W/S, T/W)$ design corner lies within bounds.
    pub(crate) feasible: bool,
}

/// Complete constraint-sizing output: optimal corner plus plottable diagram curves.
#[derive(Debug, Clone)]
pub(crate) struct ConstraintSizingResult {
    /// Sized corner geometry, wing loading, thrust-to-weight, and thrust.
    pub(crate) corner: DesignCorner,
    /// Diagram data compatible with [`crate::charts::generators::constraints`].
    pub(crate) diagram: ConstraintResult,
}

/// Installed jet/turbofan thrust lapse ratio $\alpha = T_{\text{avail}}(h, M) / T_{\text{SL}}$.
pub(crate) fn jet_thrust_lapse(
    altitude_m: f64,
    mach: f64,
    bypass_ratio: f64,
    installation_factor: f64,
) -> AexResult<f64> {
    let isa = Isa1976::new(0.0).evaluate(altitude_m)?;
    let delta = isa.pressure_pa / STANDARD_SEA_LEVEL_PRESSURE_PA;
    let theta = isa.temperature_k / STANDARD_SEA_LEVEL_TEMP_K;
    let total_ratio = 1.0 + 0.2 * mach * mach;
    let delta_0 = delta * total_ratio.powf(3.5);
    let theta_0 = theta * total_ratio;
    let theta_break = 1.07;
    let bpr_fraction = bypass_ratio.max(0.0) / (1.0 + bypass_ratio.max(0.0));
    let mach_factor = (1.0 - 0.25 * bpr_fraction * mach).max(0.15);
    let temp_derate = if theta_0 > theta_break {
        (theta_break / theta_0).powf(2.5)
    } else {
        1.0
    };
    Ok((delta_0 * mach_factor * temp_derate * installation_factor).max(0.02))
}

/// Evaluate all 4 Raymer Ch. 5 constraint curves and locate the minimum-thrust feasible corner.
pub(crate) fn solve_constraint_sizing(
    input: &ConstraintSizingInput,
) -> AexResult<ConstraintSizingResult> {
    validate_input(input)?;
    let field_isa = Isa1976::new(0.0).evaluate(input.field_elevation_m)?;
    let cruise_isa = Isa1976::new(0.0).evaluate(input.cruise_altitude_m)?;
    let sigma_to = field_isa.density_kg_m3 / STANDARD_SEA_LEVEL_DENSITY_KG_M3;
    let cruise_speed = input.cruise_mach * cruise_isa.speed_of_sound_m_s;
    let q_cruise = 0.5 * cruise_isa.density_kg_m3 * cruise_speed * cruise_speed;

    let alpha_cruise = jet_thrust_lapse(
        input.cruise_altitude_m,
        input.cruise_mach,
        input.bypass_ratio,
        input.installation_factor,
    )?;
    let alpha_to = jet_thrust_lapse(
        input.field_elevation_m,
        0.20,
        input.bypass_ratio,
        input.installation_factor,
    )?;

    let landing_ws_limit = landing_wing_loading_limit(input, field_isa.density_kg_m3);

    let mut warnings = Vec::new();
    let oei_multiplier = if input.engine_count < 2 {
        warnings.push(Diagnostic::warning(
            WarningCode::LowFidelityModel,
            "Single-engine configuration falls back to all-engine climb factor for second-segment constraint.",
            "aircraft.constraint_sizing",
        ));
        1.0
    } else {
        f64::from(input.engine_count) / f64::from(input.engine_count - 1)
    };
    let oei_tw_floor = compute_oei_tw(input, oei_multiplier, alpha_to);

    let evaluator = CurveEvaluator {
        beta_cruise: input.cruise_weight_fraction,
        alpha_cruise,
        q_cruise,
        cd0_cruise: input.cd0_cruise,
        k_cruise: input.k_cruise,
        sigma_to,
        cl_max_takeoff: input.cl_max_takeoff,
        takeoff_distance_limit_m: input.takeoff_distance_limit_m,
        alpha_to,
        oei_tw_floor,
    };

    let (raw_ws, raw_tw, feasible, controlling) = find_design_corner(
        input.wing_loading_min_pa,
        input.wing_loading_max_pa,
        landing_ws_limit,
        &evaluator,
    );

    let design_ws = (raw_ws * input.wing_loading_margin_factor)
        .min(landing_ws_limit)
        .clamp(input.wing_loading_min_pa, input.wing_loading_max_pa);
    let required_at_design = evaluator.required(design_ws);
    let design_tw = (raw_tw.max(required_at_design) * input.thrust_margin_factor).max(0.05);

    let total_weight_n = input.mtow_kg * GRAVITY_M_S2;
    let wing_area_m2 = total_weight_n / design_ws;
    let wing_span_m = (input.aspect_ratio * wing_area_m2).sqrt();
    let required_sea_level_thrust_n = design_tw * total_weight_n;
    let cruise_wing_loading_pa = design_ws * input.cruise_weight_fraction;

    let diagram = build_diagram(
        input,
        &evaluator,
        landing_ws_limit,
        design_ws,
        design_tw,
        controlling,
        warnings,
    );

    Ok(ConstraintSizingResult {
        corner: DesignCorner {
            design_wing_loading_pa: design_ws,
            cruise_wing_loading_pa,
            design_thrust_to_weight: design_tw,
            wing_area_m2,
            wing_span_m,
            required_sea_level_thrust_n,
            stall_wing_loading_limit_pa: landing_ws_limit,
            cruise_thrust_lapse: alpha_cruise,
            takeoff_thrust_lapse: alpha_to,
            feasible,
        },
        diagram,
    })
}

struct CurveEvaluator {
    beta_cruise: f64,
    alpha_cruise: f64,
    q_cruise: f64,
    cd0_cruise: f64,
    k_cruise: f64,
    sigma_to: f64,
    cl_max_takeoff: f64,
    takeoff_distance_limit_m: f64,
    alpha_to: f64,
    oei_tw_floor: f64,
}

impl CurveEvaluator {
    fn cruise(&self, wing_loading_pa: f64) -> f64 {
        let local_ws = self.beta_cruise * wing_loading_pa;
        let q = self.q_cruise;
        (self.beta_cruise / self.alpha_cruise)
            * (q * self.cd0_cruise / local_ws + self.k_cruise * local_ws / q)
    }

    fn takeoff(&self, wing_loading_pa: f64) -> f64 {
        TAKEOFF_DISTANCE_SI_FACTOR * wing_loading_pa
            / (self.sigma_to * self.cl_max_takeoff * self.takeoff_distance_limit_m * self.alpha_to)
    }

    fn oei(&self) -> f64 {
        self.oei_tw_floor
    }

    fn required(&self, wing_loading_pa: f64) -> f64 {
        self.cruise(wing_loading_pa)
            .max(self.takeoff(wing_loading_pa))
            .max(self.oei())
    }

    fn controlling_label(&self, wing_loading_pa: f64) -> &'static str {
        let c = self.cruise(wing_loading_pa);
        let t = self.takeoff(wing_loading_pa);
        let o = self.oei();
        if c >= t && c >= o {
            "cruise"
        } else if t >= o {
            "takeoff"
        } else {
            "oei_climb"
        }
    }
}

fn validate_input(input: &ConstraintSizingInput) -> AexResult<()> {
    let valid = input.mtow_kg > 0.0
        && input.aspect_ratio > 0.0
        && input.engine_count >= 1
        && input.bypass_ratio >= 0.0
        && input.installation_factor > 0.0
        && input.installation_factor <= 1.0
        && input.cruise_mach > 0.0
        && input.cruise_weight_fraction > 0.0
        && input.cruise_weight_fraction <= 1.0
        && input.landing_weight_fraction > 0.0
        && input.landing_weight_fraction <= 1.0
        && input.cd0_cruise > 0.0
        && input.cd0_subsonic > 0.0
        && input.k_cruise > 0.0
        && input.k_subsonic > 0.0
        && input.cl_max_takeoff > 0.0
        && input.cl_max_landing > 0.0
        && input.takeoff_distance_limit_m > 0.0
        && input.landing_distance_limit_m > 0.0
        && input.landing_stall_speed_limit_m_s > 0.0
        && input.oei_climb_gradient >= 0.0
        && input.wing_loading_min_pa > 0.0
        && input.wing_loading_max_pa > input.wing_loading_min_pa
        && input.thrust_margin_factor >= 1.0
        && input.wing_loading_margin_factor > 0.0
        && input.wing_loading_margin_factor <= 1.0;
    if valid {
        Ok(())
    } else {
        Err(AexError::validation(
            "INVALID_CONSTRAINT_SIZING_INPUT",
            "aircraft.constraint_sizing",
            "constraint sizing inputs must be physically positive and properly ordered",
        ))
    }
}

fn landing_wing_loading_limit(input: &ConstraintSizingInput, rho_field: f64) -> f64 {
    let landing_distance_ft = input.landing_distance_limit_m / 0.3048;
    // Raymer Eq. 5.12 jet landing correlation: S_L(ft) ~ 0.3 * V_app(kt)^2 with V_app = 1.3 V_s.
    let v_app_kt = (landing_distance_ft / 0.3).sqrt();
    let v_stall_field_m_s = (v_app_kt * 0.514_444) / 1.3;
    let v_stall_eff = v_stall_field_m_s.min(input.landing_stall_speed_limit_m_s);
    0.5 * rho_field * v_stall_eff * v_stall_eff * input.cl_max_landing
        / input.landing_weight_fraction
}

fn compute_oei_tw(input: &ConstraintSizingInput, oei_multiplier: f64, alpha_to: f64) -> f64 {
    let cl_2 = input.cl_max_takeoff / TAKEOFF_CL2_DIVISOR;
    let cd_to = input.cd0_subsonic + OEI_SECOND_SEGMENT_FLAP_DRAG + input.k_subsonic * cl_2 * cl_2;
    oei_multiplier * (cd_to / cl_2 + input.oei_climb_gradient) / alpha_to
}

fn find_design_corner(
    ws_min: f64,
    ws_max: f64,
    landing_ws_limit: f64,
    evaluator: &CurveEvaluator,
) -> (f64, f64, bool, String) {
    let ws_upper = ws_max.min(landing_ws_limit);
    if ws_upper <= ws_min {
        let tw = evaluator.required(ws_min);
        return (
            ws_min,
            tw,
            false,
            format!(
                "landing limit violated ({})",
                evaluator.controlling_label(ws_min)
            ),
        );
    }

    let mut best_ws = ws_upper;
    let mut best_tw = evaluator.required(ws_upper);
    let mut best_index = CORNER_SEARCH_SAMPLES - 1;
    let samples = CORNER_SEARCH_SAMPLES;
    let mut grid = Vec::with_capacity(samples);
    for idx in 0..samples {
        let fraction = idx as f64 / (samples - 1) as f64;
        let ws = ws_min + fraction * (ws_upper - ws_min);
        let tw = evaluator.required(ws);
        grid.push((ws, tw));
        if tw < best_tw * (1.0 - CORNER_TIE_TOLERANCE) {
            best_tw = tw;
            best_ws = ws;
            best_index = idx;
        } else if (tw - best_tw).abs() <= best_tw * CORNER_TIE_TOLERANCE && ws > best_ws {
            // Tie-breaking along a flat OEI floor selects the rightmost point (smallest wing).
            best_ws = ws;
            best_index = idx;
        }
    }

    // Refine locally inside the winning grid neighborhood using golden-section search.
    let mut left = if best_index > 0 {
        grid[best_index - 1].0
    } else {
        ws_min
    };
    let mut right = if best_index + 1 < samples {
        grid[best_index + 1].0
    } else {
        ws_upper
    };
    let inv_phi = 0.5 * (5.0_f64.sqrt() - 1.0);
    for _ in 0..REFINEMENT_ITERATIONS {
        if right - left <= 1.0e-3 {
            break;
        }
        let m1 = right - inv_phi * (right - left);
        let m2 = left + inv_phi * (right - left);
        let f1 = evaluator.required(m1);
        let f2 = evaluator.required(m2);
        if f2 <= f1 * (1.0 + CORNER_TIE_TOLERANCE) {
            left = m1;
        } else {
            right = m2;
        }
    }
    let refined_ws = right;
    let refined_tw = evaluator.required(refined_ws);
    if refined_tw < best_tw
        || ((refined_tw - best_tw).abs() <= best_tw * CORNER_TIE_TOLERANCE && refined_ws > best_ws)
    {
        best_ws = refined_ws;
        best_tw = refined_tw;
    }

    let controlling = evaluator.controlling_label(best_ws).to_owned();
    (best_ws, best_tw, true, controlling)
}

fn build_diagram(
    input: &ConstraintSizingInput,
    evaluator: &CurveEvaluator,
    landing_ws_limit: f64,
    design_ws: f64,
    design_tw: f64,
    controlling: String,
    warnings: Vec<Diagnostic>,
) -> ConstraintResult {
    let x_values: Vec<f64> = (0..DIAGRAM_SAMPLES)
        .map(|idx| {
            let fraction = idx as f64 / (DIAGRAM_SAMPLES - 1) as f64;
            input.wing_loading_min_pa
                + fraction * (input.wing_loading_max_pa - input.wing_loading_min_pa)
        })
        .collect();
    let mut cruise = Vec::with_capacity(x_values.len());
    let mut takeoff = Vec::with_capacity(x_values.len());
    let mut oei_climb = Vec::with_capacity(x_values.len());
    let mut feasible_region_mask = Vec::with_capacity(x_values.len());

    for &ws in &x_values {
        let c = evaluator.cruise(ws);
        let t = evaluator.takeoff(ws);
        let o = evaluator.oei();
        cruise.push(c);
        takeoff.push(t);
        oei_climb.push(o);
        feasible_region_mask.push(ws <= landing_ws_limit && design_tw >= c.max(t).max(o));
    }

    let mut constraints = BTreeMap::new();
    constraints.insert("cruise".to_owned(), cruise);
    constraints.insert("takeoff".to_owned(), takeoff);
    constraints.insert("oei_climb".to_owned(), oei_climb);

    ConstraintResult {
        scenario_id: "constraint_sizing".to_owned(),
        x_axis: "wing_loading_n_m2".to_owned(),
        y_axis: "thrust_to_weight [1]".to_owned(),
        wing_loading_n_m2: x_values,
        constraints,
        feasible_region_mask,
        stall_wing_loading_limit_n_m2: landing_ws_limit,
        selected_wing_loading_n_m2: design_ws,
        selected_loading: design_tw,
        active_controlling_constraint: controlling,
        warnings,
        model: ModelMetadata {
            model_id: "aircraft.constraint_sizing".to_owned(),
            model_version: "1".to_owned(),
            fidelity_level: 1,
            validity_status: "valid".to_owned(),
        },
    }
}

#[cfg(test)]
mod tests;
