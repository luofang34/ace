//! Geometry-coupled Raymer Ch. 15 conceptual component empty-weight buildup.

use crate::domain::diagnostic::{AexError, AexResult};

const LB_PER_KG: f64 = 2.204_622_621_85;
const FT_PER_M: f64 = 3.280_839_895_01;
const FT2_PER_M2: f64 = 10.763_910_416_7;
const LBF_PER_N: f64 = 0.224_808_943_1;
const DEFAULT_MAX_MTOW_CAP_KG: f64 = 95_000.0;

/// Geometric, propulsion, and mission inputs for Raymer component weight buildup.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ComponentWeightInput {
    /// Current maximum takeoff mass estimate in kilograms.
    pub(crate) mtow_kg: f64,
    /// Sized wing reference area in square metres.
    pub(crate) wing_area_m2: f64,
    /// Wing aspect ratio.
    pub(crate) aspect_ratio: f64,
    /// Wing quarter-chord sweep angle in degrees.
    pub(crate) sweep_deg: f64,
    /// Wing average thickness-to-chord ratio.
    pub(crate) thickness_ratio: f64,
    /// Wing taper ratio.
    pub(crate) taper_ratio: f64,
    /// Fuselage overall length in metres.
    pub(crate) fuselage_length_m: f64,
    /// Equivalent fuselage diameter in metres.
    pub(crate) fuselage_diameter_m: f64,
    /// Required total sea-level static installed thrust in newtons.
    pub(crate) required_sea_level_thrust_n: f64,
    /// Number of engines.
    pub(crate) engine_count: u32,
    /// Required total mission fuel mass in kilograms.
    pub(crate) fuel_mass_kg: f64,
    /// Fixed payload mass (passengers, crew, baggage) in kilograms.
    pub(crate) payload_mass_kg: f64,
    /// Passenger count for furnishings and environmental systems scaling.
    pub(crate) passenger_count: u32,
    /// Ultimate structural load factor $N_z = 1.5 n_{\text{limit}}$.
    pub(crate) ultimate_load_factor: f64,
    /// Composite structure weight reduction factor (typically `0.85..=1.0`).
    pub(crate) composite_factor: f64,
}

/// Raymer component breakdown and updated total mass closure.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ComponentWeightResult {
    /// Structural wing mass in kilograms.
    pub(crate) wing_mass_kg: f64,
    /// Structural fuselage and cabin pressure-vessel mass in kilograms.
    pub(crate) fuselage_mass_kg: f64,
    /// Empennage (horizontal + vertical tail) mass in kilograms.
    pub(crate) tail_mass_kg: f64,
    /// Landing gear mass in kilograms.
    pub(crate) gear_mass_kg: f64,
    /// Installed propulsion, inlet, nacelle, and fuel-system mass in kilograms.
    pub(crate) propulsion_mass_kg: f64,
    /// Avionics, flight controls, ECS, furnishings, and miscellaneous systems mass in kilograms.
    pub(crate) systems_mass_kg: f64,
    /// Total operating empty mass in kilograms.
    pub(crate) operating_empty_mass_kg: f64,
    /// Operating empty mass ratio $\text{OEW} / W_0$.
    pub(crate) empty_weight_fraction: f64,
    /// Updated takeoff mass estimate $\text{OEW} + W_{\text{payload}} + W_{\text{fuel}}$ capped for stability.
    pub(crate) mtow_kg: f64,
    /// Signed mass residual `uncapped_mtow_kg - input.mtow_kg` in kilograms.
    pub(crate) residual_kg: f64,
    /// `true` when empty + fuel fractions leave positive payload margin and stay below cap.
    pub(crate) closure_feasible: bool,
}

/// Evaluate Raymer Ch. 15 conceptual component weights and updated takeoff mass.
pub(crate) fn evaluate_component_weight(
    input: &ComponentWeightInput,
) -> AexResult<ComponentWeightResult> {
    validate_input(input)?;

    let w_dg_lb = input.mtow_kg * LB_PER_KG;
    let s_w_ft2 = input.wing_area_m2 * FT2_PER_M2;
    let l_f_ft = input.fuselage_length_m * FT_PER_M;
    let d_f_ft = input.fuselage_diameter_m * FT_PER_M;
    let t_sl_lbf = input.required_sea_level_thrust_n * LBF_PER_N;
    let w_fuel_lb = input.fuel_mass_kg * LB_PER_KG;
    let n_z = input.ultimate_load_factor;
    let k_comp = input.composite_factor;
    let cos_sweep = input.sweep_deg.to_radians().cos().max(0.25);

    // Wing (Raymer Eq. 15.25 transport/composite wing weight with sweep & thickness penalty).
    let wing_lb = k_comp
        * 0.0051
        * (w_dg_lb * n_z).powf(0.557)
        * s_w_ft2.powf(0.649)
        * input.aspect_ratio.powf(0.5)
        * input.thickness_ratio.powf(-0.4)
        * (1.0 + input.taper_ratio).powf(0.1)
        * (1.0 / cos_sweep)
        * (0.10 * s_w_ft2).powf(0.1);

    // Empennage scaled with wing area and design gross weight.
    let tail_area_ft2 = 0.34 * s_w_ft2;
    let tail_lb = k_comp * 4.4 * tail_area_ft2 * (w_dg_lb / 100_000.0).max(0.15).powf(0.32);

    // Pressurized supersonic fuselage + thermal/acoustic insulation.
    let fineness = (l_f_ft / d_f_ft).max(2.0);
    let s_wet_f_ft2 = std::f64::consts::PI
        * d_f_ft
        * l_f_ft
        * (1.0 - 2.0 / fineness).powf(2.0 / 3.0)
        * (1.0 + 1.0 / (fineness * fineness));
    let fuselage_lb = (0.90
        * 0.3280
        * 1.08
        * (w_dg_lb * n_z).powf(0.5)
        * l_f_ft.powf(0.25)
        * s_wet_f_ft2.powf(0.302)
        * (1.0 + 0.04 * fineness).powf(0.10))
        + 0.024 * w_dg_lb
        + 950.0;

    // Retractable landing gear.
    let gear_lb = 0.036 * w_dg_lb * (n_z / 4.5).powf(0.25);

    // Installed propulsion (engines + supersonic inlets/nozzles + fuel system).
    let engine_count_f = f64::from(input.engine_count);
    let per_engine_ratio = (t_sl_lbf / (engine_count_f * 10_000.0)).max(0.1);
    let propulsion_lb = 1.38 * (t_sl_lbf / 5.0)
        + 120.0 * engine_count_f * per_engine_ratio.powf(0.6)
        + 2.5 * w_fuel_lb.max(1.0).powf(0.55);

    // Avionics, ECS, executive cabin furnishings (passenger-count scaled), and systems.
    let systems_lb = 2_800.0 + 380.0 * f64::from(input.passenger_count) + 0.062 * w_dg_lb;

    let wing_mass_kg = wing_lb / LB_PER_KG;
    let tail_mass_kg = tail_lb / LB_PER_KG;
    let fuselage_mass_kg = fuselage_lb / LB_PER_KG;
    let gear_mass_kg = gear_lb / LB_PER_KG;
    let propulsion_mass_kg = propulsion_lb / LB_PER_KG;
    let systems_mass_kg = systems_lb / LB_PER_KG;

    let operating_empty_mass_kg = wing_mass_kg
        + tail_mass_kg
        + fuselage_mass_kg
        + gear_mass_kg
        + propulsion_mass_kg
        + systems_mass_kg;

    let uncapped_mtow_kg = operating_empty_mass_kg + input.payload_mass_kg + input.fuel_mass_kg;
    let residual_kg = uncapped_mtow_kg - input.mtow_kg;
    let empty_weight_fraction = operating_empty_mass_kg / input.mtow_kg;
    let fuel_fraction = input.fuel_mass_kg / input.mtow_kg;
    let mtow_kg = uncapped_mtow_kg.min(DEFAULT_MAX_MTOW_CAP_KG);
    let closure_feasible = (empty_weight_fraction + fuel_fraction) < 0.985
        && uncapped_mtow_kg <= DEFAULT_MAX_MTOW_CAP_KG;

    Ok(ComponentWeightResult {
        wing_mass_kg,
        fuselage_mass_kg,
        tail_mass_kg,
        gear_mass_kg,
        propulsion_mass_kg,
        systems_mass_kg,
        operating_empty_mass_kg,
        empty_weight_fraction,
        mtow_kg,
        residual_kg,
        closure_feasible,
    })
}

fn validate_input(input: &ComponentWeightInput) -> AexResult<()> {
    let valid = input.mtow_kg > 0.0
        && input.wing_area_m2 > 0.0
        && input.aspect_ratio > 0.0
        && (0.0..=75.0).contains(&input.sweep_deg)
        && input.thickness_ratio > 0.0
        && input.thickness_ratio < 0.30
        && input.taper_ratio > 0.0
        && input.taper_ratio <= 1.0
        && input.fuselage_length_m > 0.0
        && input.fuselage_diameter_m > 0.0
        && input.required_sea_level_thrust_n > 0.0
        && input.engine_count >= 1
        && input.fuel_mass_kg >= 0.0
        && input.payload_mass_kg >= 0.0
        && input.ultimate_load_factor > 0.0
        && input.composite_factor > 0.0
        && input.composite_factor <= 1.5;
    if valid {
        Ok(())
    } else {
        Err(AexError::validation(
            "INVALID_COMPONENT_WEIGHT_INPUT",
            "aircraft.component_weight",
            "component weight geometry and mass inputs must be physically positive",
        ))
    }
}

#[cfg(test)]
mod tests;
