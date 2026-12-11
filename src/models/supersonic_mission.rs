//! Five-segment Raymer mission fuel fraction model with supersonic cruise and reserve loiter.

use crate::domain::diagnostic::{AexError, AexResult};
use crate::domain::quantity::GRAVITY_M_S2;
use crate::models::atmosphere::Isa1976;

/// Mission range, aerodynamics, and propulsion inputs for conceptual fuel sizing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SupersonicMissionInput {
    /// Current maximum takeoff mass estimate in kilograms.
    pub(crate) mtow_kg: f64,
    /// Primary cruise range in metres.
    pub(crate) cruise_range_m: f64,
    /// Design cruise Mach number.
    pub(crate) cruise_mach: f64,
    /// Design cruise geometric altitude in metres.
    pub(crate) cruise_altitude_m: f64,
    /// Cruise lift-to-drag ratio $L/D$.
    pub(crate) cruise_l_over_d: f64,
    /// Best subsonic lift-to-drag ratio $(L/D)_{\max,\text{sub}}$ for reserve loiter.
    pub(crate) subsonic_l_over_d_max: f64,
    /// Installed cruise thrust-specific fuel consumption in $\text{kg}/(\text{N}\cdot\text{s})$.
    pub(crate) cruise_tsfc_kg_n_s: f64,
    /// Installed reserve/loiter TSFC in $\text{kg}/(\text{N}\cdot\text{s})$.
    pub(crate) reserve_tsfc_kg_n_s: f64,
    /// Reserve loiter duration in seconds.
    pub(crate) reserve_loiter_time_s: f64,
    /// Warmup and takeoff segment weight fraction $W_1 / W_0$.
    pub(crate) takeoff_weight_fraction: f64,
    /// Climb and transonic acceleration weight fraction $W_2 / W_1$.
    pub(crate) climb_weight_fraction: f64,
    /// Descent and landing segment weight fraction $W_4 / W_3$.
    pub(crate) descent_landing_weight_fraction: f64,
    /// Unusable/trapped fuel allowance multiplier (e.g. `0.03` for 3% extra fuel).
    pub(crate) trapped_fuel_fraction: f64,
}

/// Fuel mass and mission segment weight-fraction outputs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SupersonicMissionResult {
    /// Required total loaded fuel mass (mission + reserve + trapped) in kilograms.
    pub(crate) fuel_mass_kg: f64,
    /// Total fuel mass fraction $W_{\text{fuel}} / W_0$.
    pub(crate) fuel_fraction: f64,
    /// Representative mid-cruise weight fraction $\beta_{\text{cruise}} = \frac{1}{2}(W_2 + W_3) / W_0$.
    pub(crate) cruise_weight_fraction: f64,
    /// Representative mission landing weight fraction $\beta_{\text{land}} = W_{\text{land}} / W_0$.
    pub(crate) landing_weight_fraction: f64,
    /// Cruise true airspeed in metres per second.
    pub(crate) cruise_speed_m_s: f64,
}

/// Evaluate 5-segment Breguet mission fuel and representative phase weight fractions.
pub(crate) fn evaluate_supersonic_mission(
    input: &SupersonicMissionInput,
) -> AexResult<SupersonicMissionResult> {
    validate_input(input)?;
    let atmosphere = Isa1976::new(0.0).evaluate(input.cruise_altitude_m)?;
    let cruise_speed_m_s = input.cruise_mach * atmosphere.speed_of_sound_m_s;

    let cruise_exponent = -input.cruise_range_m * GRAVITY_M_S2 * input.cruise_tsfc_kg_n_s
        / (cruise_speed_m_s * input.cruise_l_over_d);
    let breguet_cruise = cruise_exponent.exp();

    let reserve_exponent = -input.reserve_loiter_time_s * GRAVITY_M_S2 * input.reserve_tsfc_kg_n_s
        / input.subsonic_l_over_d_max;
    let breguet_reserve = reserve_exponent.exp();

    let w2_over_w0 = input.takeoff_weight_fraction * input.climb_weight_fraction;
    let w3_over_w0 = w2_over_w0 * breguet_cruise;
    let w_end_over_w0 = w3_over_w0 * input.descent_landing_weight_fraction * breguet_reserve;

    let fuel_fraction =
        ((1.0 - w_end_over_w0) * (1.0 + input.trapped_fuel_fraction)).clamp(0.0, 0.92);
    let fuel_mass_kg = fuel_fraction * input.mtow_kg;
    let cruise_weight_fraction = 0.5 * (w2_over_w0 + w3_over_w0);
    // Reserve + trapped fuel remain onboard at normal mission landing.
    let landing_weight_fraction = (1.0 - 0.85 * fuel_fraction).clamp(0.30, 0.99);

    Ok(SupersonicMissionResult {
        fuel_mass_kg,
        fuel_fraction,
        cruise_weight_fraction,
        landing_weight_fraction,
        cruise_speed_m_s,
    })
}

fn validate_input(input: &SupersonicMissionInput) -> AexResult<()> {
    let valid = input.mtow_kg > 0.0
        && input.cruise_range_m >= 0.0
        && input.cruise_mach > 0.0
        && input.cruise_l_over_d > 0.0
        && input.subsonic_l_over_d_max > 0.0
        && input.cruise_tsfc_kg_n_s > 0.0
        && input.reserve_tsfc_kg_n_s > 0.0
        && input.reserve_loiter_time_s >= 0.0
        && (0.5..=1.0).contains(&input.takeoff_weight_fraction)
        && (0.5..=1.0).contains(&input.climb_weight_fraction)
        && (0.5..=1.0).contains(&input.descent_landing_weight_fraction)
        && (0.0..=0.2).contains(&input.trapped_fuel_fraction);
    if valid {
        Ok(())
    } else {
        Err(AexError::validation(
            "INVALID_SUPERSONIC_MISSION_INPUT",
            "aircraft.breguet_mission_fuel",
            "mission fuel inputs must have positive weights, speeds, L/D, and valid segment fractions",
        ))
    }
}

#[cfg(test)]
mod tests;
