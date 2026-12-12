use mbd_core::{GasSpecies, UNIVERSAL_GAS_CONSTANT_J_MOL_K};
use serde::{Deserialize, Serialize};

use super::thermo::{MAX_REACTIVE_SPECIES, ReactiveConserved, ReactiveMixture};

const ATM_PA: f64 = 101_325.0;

/// Finite-rate chemical kinetics model for reactive detonation and scramjet/RDE combustion.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReactionMechanism {
    /// Chemically frozen inert flow ($\dot{\omega}_k = 0$).
    Frozen,
    /// Two-step induction–exothermic detonation kinetics calibrated for $D_{\text{CJ}}$ & ZND zone.
    TwoStepDetonation {
        /// Fuel stoichiometric oxidizer-to-fuel mass ratio (`8.0` H2/O2, `4.0` CH4/O2).
        stoich_o_f: f64,
        /// Cross-over ignition threshold temperature in K (e.g. `900.0`).
        t_ignition_k: f64,
        /// Pre-exponential heat-release rate factor in 1/s.
        pre_exp_s: f64,
        /// Activation temperature $\theta_a = E_a / R_u$ in K.
        t_act_k: f64,
    },
    /// 7-species / 8-reaction reversible Evans–Schexnayder $\text{H}_2/\text{O}_2/\text{N}_2$ mechanism.
    HydrogenAir7Species,
    /// 6-species skeletal reversible $\text{CH}_4/\text{O}_2/\text{N}_2$ finite-rate mechanism.
    MethaneOx6Species,
}

impl ReactionMechanism {
    /// Standard $\text{H}_2/\text{Air}$ two-step induction–exothermic ZND kinetics.
    pub const fn default_h2_two_step() -> Self {
        Self::TwoStepDetonation {
            stoich_o_f: 7.937,
            t_ignition_k: 1_050.0,
            pre_exp_s: 1.0e9,
            t_act_k: 7_500.0,
        }
    }

    /// Standard $\text{CH}_4/\text{O}_2$ two-step induction–exothermic kinetics.
    pub const fn default_ch4_two_step() -> Self {
        Self::TwoStepDetonation {
            stoich_o_f: 3.989,
            t_ignition_k: 1_100.0,
            pre_exp_s: 1.8e7,
            t_act_k: 11_000.0,
        }
    }
}

/// Evaluates molar species production rates $\dot{\omega}_i$ in $\text{kg/(m}^3\cdot\text{s)}$
/// and total sensible heat-release rate in $\text{W/m}^3$.
pub(crate) fn compute_rates_and_qdot(
    mech: ReactionMechanism,
    mix: &ReactiveMixture,
    rho: f64,
    t_k: f64,
    y: &[f64; MAX_REACTIVE_SPECIES],
) -> ([f64; MAX_REACTIVE_SPECIES], f64) {
    let mut omega = [0.0_f64; MAX_REACTIVE_SPECIES];
    match mech {
        ReactionMechanism::Frozen => return (omega, 0.0),
        ReactionMechanism::TwoStepDetonation {
            stoich_o_f,
            t_ignition_k,
            pre_exp_s,
            t_act_k,
        } => {
            if t_k < t_ignition_k {
                return (omega, 0.0);
            }
            let f_idx = mix.fuel_index;
            let o_idx = mix.oxidizer_index;
            let p_idx = if f_idx + 2 < mix.num_species { 2 } else { 0 };
            let yf = y[f_idx].max(0.0);
            let yo = y[o_idx].max(0.0);
            if yf <= 1.0e-10 || yo <= 1.0e-10 {
                return (omega, 0.0);
            }
            let rate = pre_exp_s * rho * yf * (yo / stoich_o_f) * (-t_act_k / t_k).exp();
            omega[f_idx] = -rate;
            omega[o_idx] = -stoich_o_f * rate;
            omega[p_idx] = (1.0 + stoich_o_f) * rate;
        }
        ReactionMechanism::HydrogenAir7Species => {
            eval_h2_7sp_arrhenius(mix, rho, t_k, y, &mut omega);
        }
        ReactionMechanism::MethaneOx6Species => {
            eval_ch4_6sp_arrhenius(mix, rho, t_k, y, &mut omega);
        }
    }
    let mut qdot = 0.0;
    for i in 0..mix.num_species {
        if let Some(sp) = mix.species[i] {
            let hf_kg = sp.standard_formation_enthalpy_j_mol() / sp.molar_mass_kg_mol();
            qdot -= omega[i] * hf_kg;
        }
    }
    (omega, qdot)
}

/// Stiff Strang-split chemical ODE integrator preserving total mass, total energy, and $Y_k \ge 0$.
pub(crate) fn step_chemistry_cell(
    mech: ReactionMechanism,
    mix: &ReactiveMixture,
    state: &mut ReactiveConserved,
    dt_s: f64,
) -> f64 {
    if matches!(mech, ReactionMechanism::Frozen) || dt_s <= 0.0 {
        return 0.0;
    }
    let Ok(mut prim) = mix.primitive(state, 0) else {
        return 0.0;
    };
    let (omega0, qdot0) = compute_rates_and_qdot(
        mech,
        mix,
        prim.density,
        prim.temperature_k,
        &prim.mass_fractions,
    );
    if omega0.iter().all(|w| w.abs() < 1.0e-15) {
        return qdot0;
    }

    let mut remaining = dt_s;
    let mut sub_iters = 0usize;
    let ke = 0.5
        * (prim.velocity[0] * prim.velocity[0]
            + prim.velocity[1] * prim.velocity[1]
            + prim.velocity[2] * prim.velocity[2]);
    let target_u = state.total_energy / prim.density - ke;

    while remaining > 1.0e-15 && sub_iters < 64 {
        sub_iters = sub_iters.wrapping_add(1);
        let (omega, _) = compute_rates_and_qdot(
            mech,
            mix,
            prim.density,
            prim.temperature_k,
            &prim.mass_fractions,
        );

        // Adaptive sub-step: consume at most 20% of any decaying reactant + 80 K delta-T bound
        let mut h = remaining;
        for i in 0..mix.num_species {
            if omega[i] < -1.0e-20 {
                let rho_i = state.species_rho[i].max(0.0);
                let dt_lim = 0.20 * rho_i / (-omega[i]);
                h = h.min(dt_lim.max(1.0e-12));
            }
        }
        // Check implied thermal jump
        let cv = mix.cv(prim.temperature_k, &prim.mass_fractions);
        let mut q_step = 0.0;
        for i in 0..mix.num_species {
            if let Some(sp) = mix.species[i] {
                q_step -=
                    omega[i] * (sp.standard_formation_enthalpy_j_mol() / sp.molar_mass_kg_mol());
            }
        }
        if q_step.abs() > 1.0 {
            let dt_t = 80.0 * prim.density * cv / q_step.abs();
            h = h.min(dt_t.max(1.0e-12));
        }

        // Apply positivity-safe update and renormalize total species mass strictly to state.mass
        let mut sum_rho = 0.0;
        for i in 0..mix.num_species {
            state.species_rho[i] = (state.species_rho[i] + h * omega[i]).max(0.0);
            sum_rho += state.species_rho[i];
        }
        if sum_rho > 1.0e-15 {
            let scale = state.mass / sum_rho;
            for sr in state.species_rho.iter_mut().take(mix.num_species) {
                *sr *= scale;
            }
        }
        remaining -= h;

        // Recompute temperature T(target_u, Y_new) keeping total energy strictly conserved!
        for i in 0..mix.num_species {
            prim.mass_fractions[i] = state.species_rho[i] / state.mass;
        }
        let mut t = prim.temperature_k;
        for _ in 0..10 {
            let u_t = mix.internal_energy(t, &prim.mass_fractions);
            let res = u_t - target_u;
            if res.abs() < 1.0e-3 * mix.cv(t, &prim.mass_fractions) {
                break;
            }
            let cv_t = mix.cv(t, &prim.mass_fractions);
            t = (t - (res / cv_t).clamp(-350.0, 350.0)).clamp(150.0, 6_000.0);
        }
        prim.temperature_k = t;
    }
    qdot0
}

/// Skeletal 7-species / 8-reaction reversible Evans–Schexnayder $\text{H}_2/\text{O}_2/\text{N}_2$ kinetics.
/// Species order: `[H2(0), O2(1), H(2), O(3), OH(4), H2O(5), N2(6)]`.
fn eval_h2_7sp_arrhenius(
    mix: &ReactiveMixture,
    rho: f64,
    t_k: f64,
    y: &[f64; MAX_REACTIVE_SPECIES],
    omega: &mut [f64; MAX_REACTIVE_SPECIES],
) {
    if t_k < 750.0 || mix.num_species < 7 {
        return;
    }
    let t_cgs = t_k;
    // Concentrations in mol/cm^3 (standard combustion CGS pre-exponential units -> converted to kmol/m^3 * 1e-3)
    let mut c = [0.0_f64; 7];
    let mut mw = [1.0_f64; 7];
    for i in 0..7 {
        if let Some(sp) = mix.species[i] {
            mw[i] = sp.molar_mass_kg_mol();
            c[i] = (rho * y[i].max(0.0) / mw[i]) * 1.0e-6; // mol/cm^3
        }
    }
    let c_m = c.iter().sum::<f64>();
    // Gibbs-derived Kc(T) in mol/cm^3 units where delta_nu != 0
    let mut g_rt = [0.0_f64; 7];
    for i in 0..7 {
        if let Some(sp) = mix.species[i] {
            g_rt[i] = sp.gibbs_over_rt(t_k);
        }
    }
    let p_std_rt = ATM_PA / (UNIVERSAL_GAS_CONSTANT_J_MOL_K * t_k) * 1.0e-6; // mol/cm^3 at 1 atm
    let mut r_mol_cm3_s = [0.0_f64; 7];

    type ArrheniusRxn<'a> = (&'a [(usize, i32)], f64, f64, f64);

    // Reaction helper: A * T^b * exp(-Ta/T), with reversible equilibrium via exp(-dG/RT)
    let rxns: [ArrheniusRxn<'_>; 8] = [
        // 1: H + O2 <-> OH + O
        (&[(2, -1), (1, -1), (4, 1), (3, 1)], 2.65e16, -0.67, 8_576.0),
        // 2: O + H2 <-> OH + H
        (&[(3, -1), (0, -1), (4, 1), (2, 1)], 3.87e4, 2.70, 3_151.0),
        // 3: OH + H2 <-> H2O + H
        (&[(4, -1), (0, -1), (5, 1), (2, 1)], 2.16e8, 1.51, 1_726.0),
        // 4: OH + OH <-> H2O + O
        (&[(4, -2), (5, 1), (3, 1)], 3.57e4, 2.40, -1_062.0),
        // 5: H + H + M <-> H2 + M
        (&[(2, -2), (0, 1)], 1.0e18, -1.00, 0.0),
        // 6: H + OH + M <-> H2O + M
        (&[(2, -1), (4, -1), (5, 1)], 2.20e22, -2.00, 0.0),
        // 7: O + O + M <-> O2 + M
        (&[(3, -2), (1, 1)], 1.20e17, -1.00, 0.0),
        // 8: H2 + O2 <-> OH + OH (initiation)
        (&[(0, -1), (1, -1), (4, 2)], 1.70e13, 0.00, 24_044.0),
    ];

    for (idx, &(stoich, a_cgs, beta, ta)) in rxns.iter().enumerate() {
        let kf = a_cgs * t_cgs.powf(beta) * (-ta / t_cgs).exp();
        let mut dg = 0.0;
        let mut dnu = 0_i32;
        let mut prod_f = 1.0;
        let mut prod_r = 1.0;
        for &(sp_i, nu) in stoich {
            dg += f64::from(nu) * g_rt[sp_i];
            dnu += nu;
            if nu < 0 {
                prod_f *= c[sp_i].powi(-nu);
            } else {
                prod_r *= c[sp_i].powi(nu);
            }
        }
        let kp = (-dg.clamp(-60.0, 60.0)).exp();
        let kc = (kp * p_std_rt.powi(dnu)).max(1.0e-30);
        let third_body = if (4..=6).contains(&idx) { c_m } else { 1.0 };
        let q_rxn = third_body * kf * (prod_f - prod_r / kc);
        for &(sp_i, nu) in stoich {
            r_mol_cm3_s[sp_i] += f64::from(nu) * q_rxn;
        }
    }

    for i in 0..7 {
        // mol/(cm^3 s) -> kg/(m^3 s): * 1e6 * mw[i]
        omega[i] = r_mol_cm3_s[i] * 1.0e6 * mw[i];
    }
}

/// Skeletal 6-species reversible $\text{CH}_4/\text{O}_2/\text{N}_2$ (2-step Jones–Lindstedt style):
/// `[CH4(0), O2(1), CO(2), CO2(3), H2O(4), N2(5)]`.
fn eval_ch4_6sp_arrhenius(
    mix: &ReactiveMixture,
    rho: f64,
    t_k: f64,
    y: &[f64; MAX_REACTIVE_SPECIES],
    omega: &mut [f64; MAX_REACTIVE_SPECIES],
) {
    if t_k < 950.0 || mix.num_species < 6 {
        return;
    }
    let mw: [f64; 6] = [
        GasSpecies::CH4.molar_mass_kg_mol(),
        GasSpecies::O2.molar_mass_kg_mol(),
        GasSpecies::CO.molar_mass_kg_mol(),
        GasSpecies::CO2.molar_mass_kg_mol(),
        GasSpecies::H2O.molar_mass_kg_mol(),
        GasSpecies::N2.molar_mass_kg_mol(),
    ];
    let c: [f64; 6] = std::array::from_fn(|i| rho * y[i].max(0.0) / mw[i]); // kmol/m^3

    // R1: CH4 + 1.5 O2 -> CO + 2 H2O (Westbrook-Dryer modified)
    let r1 = if c[0] > 1.0e-12 && c[1] > 1.0e-12 {
        5.0e11 * (-15_100.0 / t_k).exp() * c[0].powf(0.7) * c[1].powf(0.8)
    } else {
        0.0
    };
    // R2: CO + 0.5 O2 <-> CO2
    let kp2 = (-(GasSpecies::CO2.gibbs_over_rt(t_k)
        - GasSpecies::CO.gibbs_over_rt(t_k)
        - 0.5 * GasSpecies::O2.gibbs_over_rt(t_k))
    .clamp(-50.0, 50.0))
    .exp();
    let kc2 =
        (kp2 * (ATM_PA / (1000.0 * UNIVERSAL_GAS_CONSTANT_J_MOL_K * t_k)).powf(-0.5)).max(1.0e-12);
    let r2_f =
        2.2e12 * (-20_100.0 / t_k).exp() * c[2] * c[4].max(1.0e-8).powf(0.5) * c[1].powf(0.25);
    let r2_b = if kc2 > 1.0e-12 {
        2.2e12 * (-20_100.0 / t_k).exp() * c[3] / kc2
    } else {
        0.0
    };
    let r2 = r2_f - r2_b;

    omega[0] = -r1 * mw[0];
    omega[1] = (-1.5 * r1 - 0.5 * r2) * mw[1];
    omega[2] = (r1 - r2) * mw[2];
    omega[3] = r2 * mw[3];
    omega[4] = (2.0 * r1) * mw[4];
}
