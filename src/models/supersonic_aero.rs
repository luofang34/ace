//! Geometry-coupled subsonic, transonic, and supersonic aerodynamics for swept wings.

use crate::domain::diagnostic::{AexError, AexResult};
use crate::models::atmosphere::Isa1976;

const STANDARD_GRAVITY_M_S2: f64 = 9.806_65;
const AIRFOIL_TECH_KAPPA_A: f64 = 0.935;
const CD_MISC_EXCESS: f64 = 0.0012;

/// Geometric, flight-condition, and optional CFD calibration inputs for swept-wing aero.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SupersonicAeroInput {
    /// Reference wing planform area in square metres.
    pub(crate) wing_area_m2: f64,
    /// Wing aspect ratio $b^2 / S$.
    pub(crate) aspect_ratio: f64,
    /// Wing quarter-chord sweep angle in degrees.
    pub(crate) sweep_deg: f64,
    /// Wing average thickness-to-chord ratio $(t/c)$.
    pub(crate) thickness_ratio: f64,
    /// Wing taper ratio $\lambda = c_{\text{tip}} / c_{\text{root}}$.
    pub(crate) taper_ratio: f64,
    /// Fuselage overall length in metres.
    pub(crate) fuselage_length_m: f64,
    /// Equivalent circular fuselage diameter in metres.
    pub(crate) fuselage_diameter_m: f64,
    /// Design cruise Mach number.
    pub(crate) cruise_mach: f64,
    /// Design cruise geometric altitude in metres.
    pub(crate) cruise_altitude_m: f64,
    /// Mid-cruise wing loading $W_{\text{cruise}} / S$ in pascals.
    pub(crate) cruise_wing_loading_pa: f64,
    /// Unswept 2D airfoil clean maximum lift coefficient.
    pub(crate) airfoil_cl_max: f64,
    /// Unswept flap lift increment at takeoff configuration.
    pub(crate) flap_delta_cl_takeoff: f64,
    /// Unswept flap lift increment at landing configuration.
    pub(crate) flap_delta_cl_landing: f64,
    /// Sears-Haack wave-drag shaping factor $E_{WD} \ge 1$.
    pub(crate) wave_drag_efficiency: f64,
    /// Optional CFD calibration offset added to subsonic zero-lift drag $C_{D0,\text{sub}}$.
    pub(crate) cfd_delta_cd0: f64,
    /// Optional CFD calibration offset added to wave drag $C_{D,\text{wave}}$.
    pub(crate) cfd_delta_cd_wave: f64,
    /// Optional CFD calibration offset added to cruise induced-drag factor $K_{\text{cruise}}$.
    pub(crate) cfd_delta_k: f64,
}

/// Geometry-coupled subsonic, transonic, and supersonic aerodynamic summary.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SupersonicAeroResult {
    /// Leading-edge sweep angle in degrees.
    pub(crate) leading_edge_sweep_deg: f64,
    /// Korn drag-divergence Mach number.
    pub(crate) drag_divergence_mach: f64,
    /// Subsonic zero-lift drag coefficient $C_{D0,\text{sub}}$.
    pub(crate) cd0_subsonic: f64,
    /// Transonic/supersonic wave-drag coefficient $C_{D,\text{wave}}$.
    pub(crate) cd_wave: f64,
    /// Total cruise zero-lift drag coefficient $C_{D0,\text{sub}} + C_{D,\text{wave}}$.
    pub(crate) cd0_cruise: f64,
    /// Subsonic induced-drag factor $K_{\text{sub}}$.
    pub(crate) k_subsonic: f64,
    /// Cruise induced-drag factor $K_{\text{cruise}}$.
    pub(crate) k_cruise: f64,
    /// Cruise lift coefficient $C_L$.
    pub(crate) cruise_cl: f64,
    /// Cruise lift-to-drag ratio $L/D$.
    pub(crate) cruise_l_over_d: f64,
    /// Best subsonic maximum lift-to-drag ratio $(L/D)_{\max,\text{sub}}$.
    pub(crate) subsonic_l_over_d_max: f64,
    /// Swept clean maximum lift coefficient.
    pub(crate) cl_max_clean: f64,
    /// Swept takeoff maximum lift coefficient.
    pub(crate) cl_max_takeoff: f64,
    /// Swept landing maximum lift coefficient.
    pub(crate) cl_max_landing: f64,
    /// Cruise dynamic pressure in pascals.
    pub(crate) cruise_dynamic_pressure_pa: f64,
    /// Cruise true airspeed in metres per second.
    pub(crate) cruise_speed_m_s: f64,
}

/// Evaluate geometry-coupled aerodynamics across subsonic, transonic, and supersonic regimes.
pub(crate) fn evaluate_swept_wing_aero(
    input: &SupersonicAeroInput,
) -> AexResult<SupersonicAeroResult> {
    validate_input(input)?;
    let atmosphere = Isa1976::new(0.0).evaluate(input.cruise_altitude_m)?;
    let cruise_speed_m_s = input.cruise_mach * atmosphere.speed_of_sound_m_s;
    let cruise_dynamic_pressure_pa =
        0.5 * atmosphere.density_kg_m3 * cruise_speed_m_s * cruise_speed_m_s;
    if cruise_dynamic_pressure_pa <= 0.0 {
        return Err(AexError::analysis(
            "INVALID_CRUISE_PRESSURE",
            "cruise dynamic pressure must remain positive",
        ));
    }
    let cruise_cl = input.cruise_wing_loading_pa / cruise_dynamic_pressure_pa;
    let sweep_rad = input.sweep_deg.to_radians();
    let sweep_le_rad = leading_edge_sweep(sweep_rad, input.aspect_ratio, input.taper_ratio);
    let leading_edge_sweep_deg = sweep_le_rad.to_degrees();

    let (cd0_subsonic_raw, k_subsonic) = subsonic_drag(input, &atmosphere, sweep_rad, sweep_le_rad);
    let drag_divergence_mach =
        korn_drag_divergence_mach(sweep_rad, input.thickness_ratio, cruise_cl);
    let cd_wave_raw = wave_drag(input, sweep_le_rad, drag_divergence_mach);
    let k_cruise_raw = blended_induced_factor(input, k_subsonic, sweep_le_rad);

    let cd0_subsonic = (cd0_subsonic_raw + input.cfd_delta_cd0).max(1.0e-4);
    let cd_wave = (cd_wave_raw + input.cfd_delta_cd_wave).max(0.0);
    let k_cruise = (k_cruise_raw + input.cfd_delta_k).max(1.0e-3);
    let cd0_cruise = cd0_subsonic + cd_wave;

    let cd_cruise = cd0_cruise + k_cruise * cruise_cl * cruise_cl;
    let cruise_l_over_d = (cruise_cl / cd_cruise).max(0.1);
    let subsonic_l_over_d_max = 1.0 / (2.0 * (cd0_subsonic * k_subsonic).sqrt());

    let cos_sweep = sweep_rad.cos().max(0.15);
    let cl_max_clean = 0.9 * input.airfoil_cl_max * cos_sweep;
    let cl_max_takeoff = cl_max_clean + input.flap_delta_cl_takeoff * cos_sweep;
    let cl_max_landing = cl_max_clean + input.flap_delta_cl_landing * cos_sweep;

    Ok(SupersonicAeroResult {
        leading_edge_sweep_deg,
        drag_divergence_mach,
        cd0_subsonic,
        cd_wave,
        cd0_cruise,
        k_subsonic,
        k_cruise,
        cruise_cl,
        cruise_l_over_d,
        subsonic_l_over_d_max,
        cl_max_clean,
        cl_max_takeoff,
        cl_max_landing,
        cruise_dynamic_pressure_pa,
        cruise_speed_m_s,
    })
}

fn validate_input(input: &SupersonicAeroInput) -> AexResult<()> {
    let valid = input.wing_area_m2 > 0.0
        && input.aspect_ratio > 0.0
        && (0.0..=75.0).contains(&input.sweep_deg)
        && input.thickness_ratio > 0.0
        && input.thickness_ratio < 0.30
        && input.taper_ratio > 0.0
        && input.taper_ratio <= 1.0
        && input.fuselage_length_m > 0.0
        && input.fuselage_diameter_m > 0.0
        && input.cruise_mach > 0.0
        && input.cruise_wing_loading_pa > 0.0
        && input.airfoil_cl_max > 0.0
        && input.flap_delta_cl_takeoff >= 0.0
        && input.flap_delta_cl_landing >= 0.0
        && input.wave_drag_efficiency > 0.0
        && STANDARD_GRAVITY_M_S2 > 0.0;
    if valid {
        Ok(())
    } else {
        Err(AexError::validation(
            "INVALID_SUPERSONIC_AERO_INPUT",
            "aircraft.swept_wing_aero",
            "aerodynamic geometry and cruise inputs must be physically positive and bounded",
        ))
    }
}

fn leading_edge_sweep(sweep_rad: f64, aspect_ratio: f64, taper_ratio: f64) -> f64 {
    let delta = (1.0 - taper_ratio) / (aspect_ratio * (1.0 + taper_ratio));
    (sweep_rad.tan() + delta)
        .atan()
        .clamp(0.0, 82.0_f64.to_radians())
}

fn turbulent_cf(reynolds: f64, mach: f64) -> f64 {
    let re = reynolds.max(1.0e5);
    0.455 / (re.log10().powf(2.58) * (1.0 + 0.144 * mach * mach).powf(0.65))
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn subsonic_drag(
    input: &SupersonicAeroInput,
    atmosphere: &crate::domain::result::AtmosphereState,
    sweep_rad: f64,
    sweep_le_rad: f64,
) -> (f64, f64) {
    let speed = input.cruise_mach * atmosphere.speed_of_sound_m_s;
    let c_mean = (input.wing_area_m2 / input.aspect_ratio).sqrt();
    let mac = c_mean * (2.0 / 3.0) * (1.0 + input.taper_ratio + input.taper_ratio.powi(2))
        / (1.0 + input.taper_ratio);
    let re_wing = atmosphere.density_kg_m3 * speed * mac / atmosphere.dynamic_viscosity_pa_s;
    let re_fuse = atmosphere.density_kg_m3 * speed * input.fuselage_length_m
        / atmosphere.dynamic_viscosity_pa_s;
    let cf_wing = turbulent_cf(re_wing, input.cruise_mach);
    let cf_fuse = turbulent_cf(re_fuse, input.cruise_mach);

    // Raymer form factors drop toward 1.0 across the sonic transition because
    // thickness pressure drag transitions into wave drag.
    let subsonic_weight = 1.0 - smoothstep(0.85, 1.05, input.cruise_mach);
    let tc = input.thickness_ratio;
    let m_eff = input.cruise_mach.min(0.95);
    let cos_c4 = sweep_rad.cos().max(0.2);
    let ff_wing_raw =
        (1.0 + 1.8 * tc + 100.0 * tc.powi(4)) * (1.34 * m_eff.powf(0.18) * cos_c4.powf(0.28));
    let ff_wing = 1.0 + subsonic_weight * (ff_wing_raw.max(1.0) - 1.0);

    let fineness = (input.fuselage_length_m / input.fuselage_diameter_m).max(2.0);
    let ff_fuse_raw = 1.0 + 60.0 / fineness.powi(3) + fineness / 400.0;
    let ff_fuse = 1.0 + subsonic_weight * (ff_fuse_raw - 1.0);

    let s_wet_wing = 2.0 * (1.0 + 0.25 * tc) * input.wing_area_m2 * 0.88;
    let s_wet_fuse = std::f64::consts::PI
        * input.fuselage_diameter_m
        * input.fuselage_length_m
        * (1.0 - 2.0 / fineness).powf(2.0 / 3.0)
        * (1.0 + 1.0 / (fineness * fineness));
    let s_wet_tail_nacelles = 0.46 * input.wing_area_m2 * 2.04;

    let sum_ff_cf_s = cf_wing * ff_wing * s_wet_wing * 1.03
        + cf_fuse * ff_fuse * s_wet_fuse
        + cf_wing * (1.0 + 0.08 * subsonic_weight) * s_wet_tail_nacelles * 1.08;
    let cd0_sub = sum_ff_cf_s / input.wing_area_m2 + CD_MISC_EXCESS;

    // Raymer Eq. 12.49 swept-wing Oswald span efficiency.
    let e_sub = (4.61
        * (1.0 - 0.045 * input.aspect_ratio.powf(0.68))
        * sweep_le_rad.cos().max(0.15).powf(0.15)
        - 3.1)
        .clamp(0.45, 0.90);
    let k_sub = 1.0 / (std::f64::consts::PI * input.aspect_ratio * e_sub);
    (cd0_sub, k_sub)
}

fn korn_drag_divergence_mach(sweep_rad: f64, thickness_ratio: f64, cruise_cl: f64) -> f64 {
    let cos_sweep = sweep_rad.cos().max(0.25);
    AIRFOIL_TECH_KAPPA_A / cos_sweep
        - thickness_ratio / (cos_sweep * cos_sweep)
        - cruise_cl.clamp(0.0, 1.5) / (10.0 * cos_sweep.powi(3))
}

fn wave_drag(input: &SupersonicAeroInput, sweep_le_rad: f64, m_dd: f64) -> f64 {
    let m = input.cruise_mach;
    let m_crit = m_dd - (0.1 / 80.0_f64).powf(1.0 / 3.0);
    let cd_trans = 20.0 * (m - m_crit).max(0.0).powi(4);

    // Raymer Ch. 12 Eq. 12.46 equivalent Sears-Haack body + swept wing thickness wave drag.
    let area_fuse =
        0.25 * std::f64::consts::PI * input.fuselage_diameter_m * input.fuselage_diameter_m;
    let area_wing_equiv =
        0.35 * input.thickness_ratio * input.wing_area_m2 / input.aspect_ratio.sqrt();
    let area_max = area_fuse + area_wing_equiv;
    let area_length_ratio = area_max / input.fuselage_length_m;
    let sears_haack_dq = 4.5 * std::f64::consts::PI * area_length_ratio * area_length_ratio;
    let sweep_le_deg = sweep_le_rad.to_degrees();
    let mach_excess = (m - 1.2).max(0.0).powf(0.57);
    let raymer_relief = (1.0
        - 0.386 * mach_excess * (1.0 - std::f64::consts::PI * sweep_le_deg.powf(0.77) / 100.0))
        .clamp(0.45, 1.05);
    let cd_wave_body =
        input.wave_drag_efficiency * raymer_relief * sears_haack_dq / input.wing_area_m2;

    // Wing thickness wave drag surges as the normal Mach number M*cos(Lambda_LE)
    // approaches and crosses sonic speed (detached vs attached leading-edge shock).
    let mach_normal = m * sweep_le_rad.cos();
    let prandtl_glauert = ((m * m - 1.0).max(0.0) + 0.15).sqrt();
    let shock_attachment = 0.22 + 0.78 / (1.0 + (-(mach_normal - 0.92) / 0.10).exp());
    let cd_wave_wing =
        4.0 * input.thickness_ratio * input.thickness_ratio / prandtl_glauert * shock_attachment;
    let cd_sup = cd_wave_body + cd_wave_wing;

    let blend = smoothstep(0.92, 1.15, m);
    (1.0 - blend) * cd_trans.min(0.03) + blend * cd_sup
}

fn blended_induced_factor(input: &SupersonicAeroInput, k_subsonic: f64, sweep_le_rad: f64) -> f64 {
    let m = input.cruise_mach;
    if m <= 0.85 {
        return k_subsonic;
    }
    let beta = (m * m - 1.0).max(0.04).sqrt();
    // Raymer Eq. 12.50 supersonic K rises cleanly as AR increases or sweep falls below Mach cone.
    let denom = (4.0 * input.aspect_ratio * beta - 2.0).max(0.5);
    let k_le = input.aspect_ratio * (m * m - 1.0).max(0.04) * sweep_le_rad.cos().max(0.15) / denom;
    let k_sup = k_subsonic.max(k_le + 0.32 / (std::f64::consts::PI * input.aspect_ratio));
    let blend = smoothstep(0.85, 1.15, m);
    (1.0 - blend) * k_subsonic + blend * k_sup
}

#[cfg(test)]
mod tests;
