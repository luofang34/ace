//! Dimensionless flow-regime classification (`Re`, `M`, `Kn`, `St`, `Ec`).

use core::f64::consts::{PI, SQRT_2};
use serde::{Deserialize, Serialize};

use crate::{FluidProblemSpec, GasCompositionKind, OrchestratorError};

const BOLTZMANN_J_K: f64 = 1.380_649e-23;

/// Dimensionless similarity parameters computed from a [`FluidProblemSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RegimeMetrics {
    /// Reynolds number $\mathrm{Re} = \rho V L / \mu$.
    pub reynolds: f64,
    /// Mach number $\mathrm{M} = V / a$.
    pub mach: f64,
    /// Knudsen number $\mathrm{Kn} = \lambda / L$.
    pub knudsen: f64,
    /// Strouhal number $\mathrm{St} = f L / V$ (`0.0` for steady cases).
    pub strouhal: f64,
    /// Eckert number $\mathrm{Ec} = V^2 / (c_p T_\infty)$.
    pub eckert: f64,
    /// Isentropic/calorically-perfect stagnation temperature estimate in K.
    pub stagnation_temperature_k: f64,
    /// Total specific enthalpy $h_0 = c_p T_\infty + V^2/2$ in J/kg.
    pub stagnation_enthalpy_j_kg: f64,
}

/// High-level physical regime used for overlapping solver selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowRegimeClass {
    /// Low-Re laminar / flapping insect or micro-air-vehicle flow ($\mathrm{Re} < 10^4, \mathrm{M} < 0.3$).
    CreepingFlappingLowRe,
    /// Moderate-to-high Re incompressible/low-Mach continuum ($\mathrm{M} < 0.3, \mathrm{Re} \ge 10^4$).
    IncompressibleSubsonic,
    /// Compressible transonic and supersonic flight ($0.3 \le \mathrm{M} < 5$).
    CompressibleTransonicSupersonic,
    /// Hypersonic continuum with moderate enthalpy ($M \ge 5, T_0 < 2500\,\mathrm{K}$).
    HypersonicContinuumCold,
    /// High-enthalpy hypersonic planetary entry / dissociated gas ($\mathrm{M} \ge 5, T_0 \ge 2500\,\mathrm{K}$).
    HypersonicHighEnthalpyReentry,
    /// Slip and transitional rarefied gas ($10^{-3} \le \mathrm{Kn} < 10$).
    TransitionalSlipRarefied,
    /// Collisionless / free-molecular VLEO flow ($\mathrm{Kn} \ge 10$).
    FreeMolecularVleo,
}

/// Full regime classification report for one problem specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegimeClassification {
    /// Primary physical flow regime.
    pub class: FlowRegimeClass,
    /// Dimensionless metrics.
    pub metrics: RegimeMetrics,
    /// True when real-gas vibrational excitation / dissociation is significant ($T_0 \ge 2000\,\mathrm{K}$).
    pub thermal_non_equilibrium_likely: bool,
    /// True when compressibility effects matter ($\mathrm{M} \ge 0.3$).
    pub compressible: bool,
}

fn effective_collision_diameter_m(gas: GasCompositionKind) -> f64 {
    match gas {
        GasCompositionKind::EarthAir => 3.60e-10,
        GasCompositionKind::EarthVleo => 3.25e-10,
        GasCompositionKind::MarsCo2 | GasCompositionKind::VenusCo2 => 3.31e-10,
        GasCompositionKind::TitanN2Ch4 => 3.65e-10,
        GasCompositionKind::JupiterH2He => 2.85e-10,
    }
}

/// Computes `(Re, M, Kn, St, Ec)` and classifies a [`FluidProblemSpec`].
pub fn classify(spec: &FluidProblemSpec) -> Result<RegimeClassification, OrchestratorError> {
    spec.validate()?;
    let f = &spec.freestream;
    let l_ref = spec.geometry.characteristic_length_m();
    let sound_speed = (f.gamma * f.gas_constant_j_kg_k * f.temperature_k).sqrt();
    let mach = f.speed_m_s / sound_speed;
    let reynolds = f.density_kg_m3 * f.speed_m_s * l_ref / f.viscosity_pa_s;
    let mfp = f.mean_free_path_m.unwrap_or_else(|| {
        let d = effective_collision_diameter_m(f.gas);
        BOLTZMANN_J_K * f.temperature_k / (SQRT_2 * PI * d * d * f.pressure_pa)
    });
    let knudsen = mfp / l_ref;
    let strouhal = spec
        .geometry
        .unsteady_frequency_hz()
        .map_or(0.0, |freq| freq * l_ref / f.speed_m_s);
    let cp = f.gamma * f.gas_constant_j_kg_k / (f.gamma - 1.0);
    let eckert = (f.speed_m_s * f.speed_m_s) / (cp * f.temperature_k);
    let stagnation_temperature_k = f.temperature_k * (1.0 + 0.5 * (f.gamma - 1.0) * mach * mach);
    let stagnation_enthalpy_j_kg = cp * f.temperature_k + 0.5 * f.speed_m_s * f.speed_m_s;

    let class = if knudsen >= 10.0 {
        FlowRegimeClass::FreeMolecularVleo
    } else if knudsen >= 1.0e-3 || spec.physics.rarefied_dsmc {
        FlowRegimeClass::TransitionalSlipRarefied
    } else if mach < 0.3 {
        if reynolds < 1.0e4 || spec.physics.fsi_coupled || strouhal > 0.05 {
            FlowRegimeClass::CreepingFlappingLowRe
        } else {
            FlowRegimeClass::IncompressibleSubsonic
        }
    } else if mach < 5.0 {
        FlowRegimeClass::CompressibleTransonicSupersonic
    } else if stagnation_temperature_k >= 2_500.0 || spec.physics.non_equilibrium_chemistry {
        FlowRegimeClass::HypersonicHighEnthalpyReentry
    } else {
        FlowRegimeClass::HypersonicContinuumCold
    };

    Ok(RegimeClassification {
        class,
        metrics: RegimeMetrics {
            reynolds,
            mach,
            knudsen,
            strouhal,
            eckert,
            stagnation_temperature_k,
            stagnation_enthalpy_j_kg,
        },
        thermal_non_equilibrium_likely: stagnation_temperature_k >= 2_000.0,
        compressible: mach >= 0.3,
    })
}
