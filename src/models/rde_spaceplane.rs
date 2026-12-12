//! Rotating Detonation Engine (RDE) RBCC point performance and Mach 0–8 ascent sizing models.

use glam::DVec3;
use mbd_core::{AmbientGas, ComponentId};
use mbd_systems::fluid::{FluidSpecies, TankId};
use mbd_systems::propulsion::{
    InletIsolatorSpec, RdeCombustorSpec, RdeCycleEval, RdeOperatingMode, RdeRbccSpec,
    evaluate_rde_rbcc_point,
};

use crate::domain::diagnostic::{AexError, AexResult};
use crate::domain::quantity::GRAVITY_M_S2;
use crate::models::atmosphere::Isa1976;

const ORBITAL_ENERGY_SPEED_REF_M_S: f64 = 7_900.0;

/// Single operating-point inputs for [`evaluate_rde_point`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RdePropulsionPointInput {
    /// Geometric flight altitude in m (`0..=86_000`).
    pub altitude_m: f64,
    /// Freestream flight Mach number (`>= 0`).
    pub mach: f64,
    /// Angle of attack in degrees.
    pub angle_of_attack_deg: f64,
    /// Mode override: `0` auto-schedule by Mach, `1` EjectorRde, `2` AirbreathingRde, `3` PureRocketRde.
    pub mode_select: f64,
    /// Combustor equivalence ratio $\phi \in (0, 2.0]$.
    pub equivalence_ratio: f64,
    /// Inlet cowl geometric capture area in $\text{m}^2$.
    pub capture_area_m2: f64,
    /// Design on-shock cruise Mach number.
    pub design_mach: f64,
    /// Minimum inlet self-starting Mach number.
    pub min_start_mach: f64,
    /// Isolator duct length-to-height ratio $L/H$.
    pub isolator_l_over_h: f64,
    /// AoA distortion limit in degrees before separation/unstart.
    pub aoa_limit_deg: f64,
    /// Subcritical spillage drag coefficient.
    pub spillage_drag_coeff: f64,
    /// RDE annulus cross-sectional area in $\text{m}^2$.
    pub annulus_area_m2: f64,
    /// Single-Expansion Ramp Nozzle exit-to-annulus area ratio.
    pub nozzle_area_ratio: f64,
    /// Kaemming–Paxson Equivalent Available Pressure gain coefficient (`>= 0`).
    pub eap_gain_coeff: f64,
    /// Detonation heat-release efficiency in `(0, 1]`.
    pub combustion_efficiency: f64,
    /// CFD-calibratable Waltrup–Billig isolator unstart margin multiplier.
    pub isolator_unstart_factor: f64,
    /// Regenerative cooling wall area in $\text{m}^2$.
    pub wall_area_m2: f64,
    /// Wall heat-transfer Stanton number.
    pub wall_stanton: f64,
    /// Embedded rocket-ejector sea-level thrust in N.
    pub ejector_rocket_thrust_n: f64,
    /// Vacuum rocket specific impulse in s.
    pub rocket_isp_vac_s: f64,
    /// Sea-level rocket specific impulse in s.
    pub rocket_isp_sl_s: f64,
    /// Rocket oxidizer-to-fuel mass ratio.
    pub rocket_o_f_ratio: f64,
}

/// Steady RDE-RBCC cycle point outputs returned by [`evaluate_rde_point`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RdePropulsionPointOutput {
    /// Net axial thrust after inlet spillage drag in N.
    pub net_thrust_n: f64,
    /// Effective specific impulse in s.
    pub specific_impulse_s: f64,
    /// LH2 fuel mass flow in kg/s.
    pub fuel_flow_kg_s: f64,
    /// LOX oxidizer mass flow in kg/s.
    pub oxidizer_flow_kg_s: f64,
    /// Kaemming–Paxson stagnation pressure gain ratio $p_{t,\text{EAP}} / p_{t,3}$.
    pub eap_gain_ratio: f64,
    /// Waltrup–Billig isolator unstart margin (`> 0` started; `<= 0` unstarted).
    pub isolator_unstart_margin: f64,
    /// Mean combustor + nozzle wall heat flux in $\text{W/m}^2$.
    pub wall_heat_flux_w_m2: f64,
    /// Ratio of wall heat load to LH2 regenerative heat-sink capacity (`<= 1.0` thermally safe).
    pub regen_cooling_ratio: f64,
    /// Active operating mode code (`0`=Ejector, `1`=AirbreathingRde, `2`=PureRocket, `3`=Unstarted).
    pub mode_code: f64,
    /// Raw underlying `mbd-systems` cycle evaluation.
    pub raw_eval: RdeCycleEval,
}

/// Ascent sizing inputs for [`evaluate_rde_ascent`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RdeAscentInput {
    /// Reference propulsion engine sizing parameters evaluated along trajectory.
    pub engine: RdePropulsionPointInput,
    /// Structure/empty dry mass in kg (excluding tanks/TPS growth or used as baseline OEW).
    pub structure_dry_mass_kg: f64,
    /// Payload mass in kg.
    pub payload_mass_kg: f64,
    /// Vehicle reference wing/lifting-body planform area in $\text{m}^2$.
    pub planform_area_m2: f64,
    /// Hypersonic lift-to-drag ratio representative of waverider ascent.
    pub ascent_l_over_d: f64,
    /// Mach number where ejector transitions to pure airbreathing RDE.
    pub ejector_cutoff_mach: f64,
    /// Mach number where airbreathing RDE transitions to closed-cycle rocket RDE.
    pub rocket_transition_mach: f64,
    /// Target trajectory total effective $\Delta V$ (including gravity/drag losses) in m/s.
    pub target_delta_v_m_s: f64,
    /// Number of airbreathing RDE propulsion pods/modules.
    pub engine_count: f64,
}

/// Integrated RBCC ascent propellant closure, cooling, and unstart envelope outputs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RdeAscentOutput {
    /// Gross takeoff mass (dry + LH2 + LOX + payload) in kg.
    pub gtow_kg: f64,
    /// Total loaded liquid hydrogen mass in kg.
    pub lh2_mass_kg: f64,
    /// Total loaded liquid oxygen mass in kg.
    pub lox_mass_kg: f64,
    /// Total propellant mass fraction $(m_{\text{LH}_2} + m_{\text{LOX}}) / m_0$.
    pub propellant_fraction: f64,
    /// Trajectory-minimum isolator unstart margin (`> 0` avoids inlet unstart across ascent).
    pub min_isolator_unstart_margin: f64,
    /// Trajectory-maximum regenerative cooling heat load ratio (`<= 1.0` thermally feasible).
    pub max_regen_cooling_ratio: f64,
    /// Effective mission-averaged specific impulse in s.
    pub effective_ascent_isp_s: f64,
    /// Available payload margin above `payload_mass_kg` at fixed structural fraction in kg.
    pub payload_margin_kg: f64,
    /// Feasibility flag (`1.0` if closure, unstart margin, and cooling limits all pass, else `0.0`).
    pub closure_feasible: f64,
}

/// Converts point inputs into an `mbd_systems::propulsion::RdeRbccSpec`.
pub(crate) fn to_rbcc_spec(input: &RdePropulsionPointInput) -> RdeRbccSpec {
    RdeRbccSpec {
        site: ComponentId(0),
        mount_offset_local_m: DVec3::new(-4.0, 0.0, 0.0),
        thrust_axis_local: DVec3::X,
        inlet: InletIsolatorSpec {
            capture_area_m2: input.capture_area_m2,
            design_mach: input.design_mach,
            min_start_mach: input.min_start_mach,
            isolator_length_to_height: input.isolator_l_over_h,
            aoa_distortion_limit_rad: input.aoa_limit_deg.to_radians().max(1.0e-3),
            spillage_drag_coeff: input.spillage_drag_coeff,
            unstart_moment_arm_m: DVec3::new(0.0, 0.4, 0.2),
        },
        combustor: RdeCombustorSpec {
            annulus_area_m2: input.annulus_area_m2,
            nozzle_area_ratio: input.nozzle_area_ratio,
            eap_gain_coeff: input.eap_gain_coeff,
            combustion_efficiency: input.combustion_efficiency.clamp(0.1, 1.0),
            isolator_unstart_factor: input.isolator_unstart_factor.max(0.1),
            wall_area_m2: input.wall_area_m2,
            wall_stanton: input.wall_stanton,
            max_regen_fuel_temp_k: 950.0,
            sern_lift_fraction: 0.08,
            sern_pitch_arm_m: 3.5,
            ejector_rocket_thrust_n: input.ejector_rocket_thrust_n,
            rocket_isp_vac_s: input.rocket_isp_vac_s,
            rocket_isp_sl_s: input.rocket_isp_sl_s,
            rocket_o_f_ratio: input.rocket_o_f_ratio,
        },
        fuel_tank: TankId(0),
        oxidizer_tank: Some(TankId(1)),
        min_oxidizer_mass_fraction: 0.12,
        spool_tau_s: 0.08,
    }
}

/// Evaluates one RDE-RBCC propulsion operating point using ISA atmosphere and NASA-7 cycle physics.
pub fn evaluate_rde_point(input: &RdePropulsionPointInput) -> AexResult<RdePropulsionPointOutput> {
    let atmo = Isa1976::new(0.0).evaluate(input.altitude_m)?;
    let spec = to_rbcc_spec(input);
    let ambient = AmbientGas::earth_air(atmo.pressure_pa, atmo.temperature_k)
        .map_err(|e| AexError::analysis("RDE_AMBIENT_INVALID", e.to_string()))?;
    let aoa_rad = input.angle_of_attack_deg.to_radians();
    let commanded = match input.mode_select.round() as i32 {
        1 => RdeOperatingMode::EjectorRde,
        2 => RdeOperatingMode::AirbreathingRde,
        3 => RdeOperatingMode::PureRocketRde,
        _ => {
            if input.mach < input.min_start_mach + 0.15 {
                RdeOperatingMode::EjectorRde
            } else if atmo.density_kg_m3 < 1.0e-3 || input.mach > input.design_mach + 3.0 {
                RdeOperatingMode::PureRocketRde
            } else {
                RdeOperatingMode::AirbreathingRde
            }
        }
    };
    let eval = evaluate_rde_rbcc_point(
        &spec,
        FluidSpecies::LiquidHydrogen,
        ambient,
        input.mach.max(0.0),
        aoa_rad,
        commanded,
        input.equivalence_ratio,
    )
    .map_err(|e| AexError::analysis("RDE_CYCLE_FAILED", e.to_string()))?;

    let aoa_exceeded = aoa_rad.abs() > spec.inlet.aoa_distortion_limit_rad;
    let mach_too_low =
        matches!(commanded, RdeOperatingMode::AirbreathingRde) && input.mach < input.min_start_mach;
    let mut margin = 1.0 - eval.isolator_backpressure_ratio;
    if aoa_exceeded && input.mach > input.min_start_mach {
        margin = margin.min(-0.25);
    }
    if mach_too_low {
        margin = margin.min(-0.15);
    }
    let unstarted = matches!(commanded, RdeOperatingMode::AirbreathingRde) && margin <= 0.0;
    let effective_eval = if unstarted {
        evaluate_rde_rbcc_point(
            &spec,
            FluidSpecies::LiquidHydrogen,
            ambient,
            input.mach.max(0.0),
            aoa_rad,
            RdeOperatingMode::Unstarted,
            input.equivalence_ratio,
        )
        .map_err(|e| AexError::analysis("RDE_CYCLE_FAILED", e.to_string()))?
    } else {
        eval
    };

    // LH2 regenerative capacity: ~12.5 MJ/kg from 25 K liquid to max injector temperature 950 K
    let coolant_capacity_w = (effective_eval.fuel_flow_kg_s * 12.5e6).max(1.0);
    let regen_cooling_ratio = effective_eval.wall_heat_flux_w / coolant_capacity_w;
    let wall_heat_flux_w_m2 = if input.wall_area_m2 > 1.0e-6 {
        effective_eval.wall_heat_flux_w / input.wall_area_m2
    } else {
        0.0
    };
    let mode_code = if unstarted {
        3.0
    } else {
        match commanded {
            RdeOperatingMode::EjectorRde => 0.0,
            RdeOperatingMode::AirbreathingRde => 1.0,
            RdeOperatingMode::PureRocketRde => 2.0,
            RdeOperatingMode::Off | RdeOperatingMode::Unstarted => 3.0,
        }
    };

    Ok(RdePropulsionPointOutput {
        net_thrust_n: effective_eval.net_thrust_n,
        specific_impulse_s: effective_eval.effective_isp_s,
        fuel_flow_kg_s: effective_eval.fuel_flow_kg_s,
        oxidizer_flow_kg_s: effective_eval.ox_flow_kg_s,
        eap_gain_ratio: effective_eval.eap_gain_ratio,
        isolator_unstart_margin: margin,
        wall_heat_flux_w_m2,
        regen_cooling_ratio,
        mode_code,
        raw_eval: effective_eval,
    })
}

/// Integrates a multi-mode RBCC spaceplane ascent (Ejector -> Airbreathing RDE -> Rocket RDE).
pub fn evaluate_rde_ascent(input: &RdeAscentInput) -> AexResult<RdeAscentOutput> {
    let n_pod = input.engine_count.max(1.0);
    let dv_total = input.target_delta_v_m_s.max(500.0);
    let _aero_ref = (input.planform_area_m2, ORBITAL_ENERGY_SPEED_REF_M_S);

    // Stage 1: Sea-level-to-Mach-1.8 Ejector RDE acceleration
    let ejector_stations = [(0.5, 2_000.0), (1.3, 8_000.0)];
    let mut isp_ej_sum = 0.0;
    let mut min_margin = f64::INFINITY;
    let mut max_cool = 0.0_f64;
    for (mach, alt) in ejector_stations {
        let pt = evaluate_rde_point(&RdePropulsionPointInput {
            altitude_m: alt,
            mach,
            mode_select: 1.0,
            ..input.engine
        })?;
        isp_ej_sum += pt.specific_impulse_s.max(250.0);
        max_cool = max_cool.max(pt.regen_cooling_ratio);
    }
    let isp_ej = (isp_ej_sum / 2.0) * (1.0 - 0.15 / input.ascent_l_over_d.max(1.5));

    // Stage 2: Airbreathing RDE constant-dynamic-pressure climb corridor
    let m_trans = input
        .rocket_transition_mach
        .max(input.ejector_cutoff_mach + 0.5);
    let m_samples = [
        (input.ejector_cutoff_mach + 0.2).min(m_trans),
        0.5 * (input.ejector_cutoff_mach + m_trans),
        m_trans,
    ];
    let mut isp_ab_sum = 0.0;
    for m in m_samples {
        let alt = (11_000.0 + 3_500.0 * (m - 1.8).max(0.0)).clamp(8_000.0, 42_000.0);
        let pt = evaluate_rde_point(&RdePropulsionPointInput {
            altitude_m: alt,
            mach: m,
            mode_select: 2.0,
            ..input.engine
        })?;
        isp_ab_sum += pt.specific_impulse_s.max(200.0);
        min_margin = min_margin.min(pt.isolator_unstart_margin);
        max_cool = max_cool.max(pt.regen_cooling_ratio);
    }
    let isp_ab = (isp_ab_sum / 3.0) * (1.0 - 0.25 / input.ascent_l_over_d.max(2.0));

    // Stage 3: Pure-rocket RDE exo-atmospheric insertion above m_trans
    let rocket_pt = evaluate_rde_point(&RdePropulsionPointInput {
        altitude_m: 48_000.0,
        mach: m_trans,
        mode_select: 3.0,
        ..input.engine
    })?;
    max_cool = max_cool.max(rocket_pt.regen_cooling_ratio);
    let isp_rkt = rocket_pt.specific_impulse_s.max(300.0);

    // Compute delta-V splits across modes (nominal 310 m/s sound speed average along climb)
    let dv1 = (input.ejector_cutoff_mach * 320.0).min(0.18 * dv_total);
    let dv2 = ((m_trans - input.ejector_cutoff_mach).max(0.5) * 305.0).min(dv_total - dv1);
    let dv3 = (dv_total - dv1 - dv2).max(0.0);

    // Back-solve rocket/propellant mass ratios from burnout (dry + payload) up to GTOW
    let m_final = input.structure_dry_mass_kg + input.payload_mass_kg;
    let mr3 = (dv3 / (isp_rkt * GRAVITY_M_S2)).exp();
    let mr2 = (dv2 / (isp_ab * GRAVITY_M_S2)).exp();
    let mr1 = (dv1 / (isp_ej * GRAVITY_M_S2)).exp();

    let m_after2 = m_final * mr3;
    let m_prop3 = m_after2 - m_final;
    let m_after1 = m_after2 * mr2;
    let m_prop2 = m_after1 - m_after2;
    let gtow_kg = m_after1 * mr1;
    let m_prop1 = gtow_kg - m_after1;

    let of_rkt = input.engine.rocket_o_f_ratio.max(1.0);
    let f_ox3 = of_rkt / (1.0 + of_rkt);
    let f_ox1 = 0.72; // Ejector mixes onboard LOX + captured air
    let lox_mass_kg = m_prop3 * f_ox3 + m_prop1 * f_ox1;
    let lh2_mass_kg = (m_prop1 + m_prop2 + m_prop3 - lox_mass_kg).max(0.0);
    let prop_total = lh2_mass_kg + lox_mass_kg;
    let propellant_fraction = prop_total / gtow_kg.max(1.0);
    let effective_ascent_isp_s =
        dv_total / (GRAVITY_M_S2 * (gtow_kg / m_final.max(1.0)).ln().max(1.0e-6));

    // Check thrust-to-weight sufficiency at runway takeoff using pod count
    let sl_pt = evaluate_rde_point(&RdePropulsionPointInput {
        altitude_m: 0.0,
        mach: 0.05,
        mode_select: 1.0,
        ..input.engine
    })?;
    let tw_to = (n_pod * sl_pt.net_thrust_n) / (gtow_kg * GRAVITY_M_S2).max(1.0);
    let min_tw = 0.65;
    let payload_margin_kg = if tw_to >= min_tw {
        (gtow_kg - prop_total - input.structure_dry_mass_kg - input.payload_mass_kg).max(0.0)
            + 0.05 * input.payload_mass_kg * (tw_to - min_tw).min(1.0)
    } else {
        (tw_to - min_tw) * gtow_kg
    };

    let feasible = payload_margin_kg >= 0.0 && min_margin > 0.0 && max_cool <= 1.0;
    Ok(RdeAscentOutput {
        gtow_kg,
        lh2_mass_kg,
        lox_mass_kg,
        propellant_fraction,
        min_isolator_unstart_margin: min_margin,
        max_regen_cooling_ratio: max_cool,
        effective_ascent_isp_s,
        payload_margin_kg,
        closure_feasible: if feasible { 1.0 } else { 0.0 },
    })
}
