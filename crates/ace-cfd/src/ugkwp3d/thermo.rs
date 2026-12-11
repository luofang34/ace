use core::f64::consts::PI;
use serde::{Deserialize, Serialize};

use mbd_core::{GasComposition, GasSpecies, UNIVERSAL_GAS_CONSTANT_J_MOL_K};

use crate::CfdError;

/// Conservative 3D two-temperature state `[rho, rho*u, rho*v, rho*w, rho*E, rho*e_v]` in SI units.
pub type Conserved3D = [f64; 6];

/// Primitive 3D state in SI units with optional separate vibrational temperature.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Primitive3D {
    /// Mass density in $\text{kg/m}^3$.
    pub density: f64,
    /// Cartesian velocity vector `[u, v, w]` in m/s.
    pub velocity: [f64; 3],
    /// Static pressure in Pa.
    pub pressure: f64,
    /// Translational-rotational temperature in K.
    pub temperature_tr: f64,
    /// Vibrational temperature in K (`== temperature_tr` when single-temperature).
    pub temperature_v: f64,
}

/// Serializable preset selector for planetary and test gas compositions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanetaryGasPreset {
    /// Standard Earth dry air ($\text{N}_2/\text{O}_2/\text{Ar}/\text{CO}_2$).
    EarthAir,
    /// Earth 200 km VLEO thermosphere rich in atomic oxygen $\text{O}$.
    EarthVleo200km,
    /// Martian $\text{CO}_2$-dominated atmosphere.
    MarsCo2,
    /// Venusian dense $\text{CO}_2$/$\text{N}_2$ atmosphere.
    VenusCo2,
    /// Titan nitrogen-methane atmosphere ($\text{N}_2$/$\text{CH}_4$/$\text{H}_2$).
    TitanN2Ch4,
    /// Jovian hydrogen-helium mixture ($\text{H}_2$/$\text{He}$).
    JupiterH2He,
    /// Pure monatomic argon ($\gamma = 5/3$).
    MonatomicArgon,
}

impl PlanetaryGasPreset {
    /// Builds the corresponding [`PlanetaryGas`] configuration.
    pub fn into_gas(self, two_temperature: bool) -> PlanetaryGas {
        match self {
            Self::EarthAir => PlanetaryGas::earth_air(two_temperature),
            Self::EarthVleo200km => PlanetaryGas::earth_vleo_200km(two_temperature),
            Self::MarsCo2 => PlanetaryGas::mars_co2(two_temperature),
            Self::VenusCo2 => PlanetaryGas::venus_co2(two_temperature),
            Self::TitanN2Ch4 => PlanetaryGas::titan_n2_ch4(two_temperature),
            Self::JupiterH2He => PlanetaryGas::jupiter_h2_he(two_temperature),
            Self::MonatomicArgon => PlanetaryGas::argon(),
        }
    }
}

/// Multi-species planetary gas wrapper backed by `mbd_core::GasComposition`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanetaryGas {
    /// Underlying chemical species mixture from `mbd-core`.
    pub composition: GasComposition,
    /// Enable separate translational-rotational and vibrational energy equation (Park 2-T style).
    pub two_temperature: bool,
    /// Optional constant adiabatic index override (used by exact analytic benchmarks).
    pub frozen_gamma: Option<f64>,
    /// Optional constant viscosity override at `ref_temperature_k` for VHS scaling.
    pub ref_viscosity_override: Option<f64>,
    /// Reference temperature for `ref_viscosity_override` in K.
    pub ref_temperature_k: f64,
    /// VHS viscosity temperature exponent $\omega \in [0.5, 1.0]$.
    pub vhs_omega: f64,
    /// Optional Prandtl number override (defaults to `composition.prandtl_number`).
    pub prandtl_override: Option<f64>,
}

impl PlanetaryGas {
    /// Creates a planetary gas model from any [`mbd_core::GasComposition`].
    pub fn from_composition(composition: GasComposition, two_temperature: bool) -> Self {
        Self {
            composition,
            two_temperature,
            frozen_gamma: None,
            ref_viscosity_override: None,
            ref_temperature_k: 288.15,
            vhs_omega: 0.74,
            prandtl_override: None,
        }
    }

    /// Standard Earth dry air ($\text{N}_2/\text{O}_2/\text{Ar}/\text{CO}_2$).
    pub fn earth_air(two_temperature: bool) -> Self {
        Self::from_composition(GasComposition::earth_dry_air(), two_temperature)
    }

    /// Earth 200 km VLEO thermosphere rich in atomic oxygen.
    pub fn earth_vleo_200km(two_temperature: bool) -> Self {
        Self::from_composition(GasComposition::earth_vleo_200km(), two_temperature)
    }

    /// Martian $\text{CO}_2$-dominated atmosphere.
    pub fn mars_co2(two_temperature: bool) -> Self {
        Self::from_composition(GasComposition::mars_air(), two_temperature)
    }

    /// Venusian $\text{CO}_2/\text{N}_2$ atmosphere.
    pub fn venus_co2(two_temperature: bool) -> Self {
        Self::from_composition(GasComposition::venus_air(), two_temperature)
    }

    /// Titan $\text{N}_2/\text{CH}_4/\text{H}_2$ atmosphere.
    pub fn titan_n2_ch4(two_temperature: bool) -> Self {
        let comp = GasComposition::from_mole_fractions(&[
            (GasSpecies::N2, 0.950),
            (GasSpecies::CH4, 0.049),
            (GasSpecies::H2, 0.001),
        ])
        .unwrap_or_else(|_| GasComposition::earth_dry_air());
        Self::from_composition(comp, two_temperature)
    }

    /// Jovian $\text{H}_2/\text{He}$ mixture.
    pub fn jupiter_h2_he(two_temperature: bool) -> Self {
        let comp = GasComposition::from_mole_fractions(&[
            (GasSpecies::H2, 0.898),
            (GasSpecies::He, 0.102),
        ])
        .unwrap_or_else(|_| GasComposition::earth_dry_air());
        Self::from_composition(comp, two_temperature)
    }

    /// Pure monatomic argon ($\gamma = 5/3$, no vibrational modes).
    pub fn argon() -> Self {
        let comp = GasComposition::from_mole_fractions(&[(GasSpecies::Ar, 1.0)])
            .unwrap_or(GasComposition::VACUUM);
        let mut g = Self::from_composition(comp, false);
        g.frozen_gamma = Some(5.0 / 3.0);
        g.vhs_omega = 0.81;
        g
    }

    /// Validates mixture composition and overrides.
    pub fn validate(self) -> Result<(), CfdError> {
        if self.composition.is_empty() || self.composition.molar_mass_kg_mol() <= 0.0 {
            return Err(CfdError::Configuration(
                "PlanetaryGas cannot use empty/vacuum composition".into(),
            ));
        }
        if let Some(g) = self.frozen_gamma
            && (!g.is_finite() || g <= 1.0 || g > 5.0 / 3.0 + 1.0e-9)
        {
            return Err(CfdError::Configuration(
                "frozen_gamma must lie in (1.0, 5/3]".into(),
            ));
        }
        if !self.vhs_omega.is_finite() || !(0.5..=1.0).contains(&self.vhs_omega) {
            return Err(CfdError::Configuration(
                "vhs_omega must lie in [0.5, 1.0]".into(),
            ));
        }
        if let Some(mu) = self.ref_viscosity_override
            && (!mu.is_finite()
                || mu <= 0.0
                || !self.ref_temperature_k.is_finite()
                || self.ref_temperature_k <= 0.0)
        {
            return Err(CfdError::Configuration(
                "viscosity override and ref_temperature_k must be positive finite".into(),
            ));
        }
        Ok(())
    }

    /// Specific gas constant $R$ in $\text{J}/(\text{kg}\cdot\text{K})$.
    pub fn gas_constant(self) -> f64 {
        let mm = self.composition.molar_mass_kg_mol().max(1.0e-12);
        UNIVERSAL_GAS_CONSTANT_J_MOL_K / mm
    }

    /// Mole-weighted active rotational/frozen internal degrees of freedom $K_{\text{rot}}$.
    pub fn rotational_dof(self) -> f64 {
        if let Some(gamma) = self.frozen_gamma {
            // In 3D, gamma = (5 + K) / (3 + K) => K = 2/(gamma - 1) - 3.
            return (2.0 / (gamma - 1.0) - 3.0).max(0.0);
        }
        if self.two_temperature {
            self.composition
                .as_slice()
                .iter()
                .map(|e| e.mole_fraction * species_rotational_dof(e.species))
                .sum()
        } else {
            let gamma = self
                .composition
                .adiabatic_index(self.ref_temperature_k)
                .max(1.05);
            (2.0 / (gamma - 1.0) - 3.0).max(0.0)
        }
    }

    /// Active translational-rotational adiabatic index $\gamma_{\text{tr}}$.
    pub fn gamma_tr(self, _temperature_k: f64) -> f64 {
        if let Some(gamma) = self.frozen_gamma {
            return gamma;
        }
        let k = self.rotational_dof();
        (5.0 + k) / (3.0 + k)
    }

    /// Dynamic viscosity in $\text{Pa}\cdot\text{s}$ at `temperature_k`.
    pub fn viscosity(self, temperature_k: f64) -> f64 {
        let t = temperature_k.max(1.0);
        if let Some(mu_ref) = self.ref_viscosity_override {
            mu_ref * (t / self.ref_temperature_k).powf(self.vhs_omega)
        } else {
            self.composition.dynamic_viscosity_pa_s(t).max(1.0e-12)
        }
    }

    /// Prandtl number at `temperature_k` via Eucken polyatomic relation $\frac{4\gamma}{9\gamma-5}$.
    pub fn prandtl(self, temperature_k: f64) -> f64 {
        if let Some(pr) = self.prandtl_override {
            pr
        } else {
            let g = self.gamma_tr(temperature_k);
            (4.0 * g / (9.0 * g - 5.0).max(1.0e-6)).clamp(0.1, 2.0)
        }
    }

    /// Acoustic speed in m/s from primitive state.
    pub fn sound_speed(self, prim: Primitive3D) -> f64 {
        let g = self.gamma_tr(prim.temperature_tr);
        (g * prim.pressure / prim.density).sqrt()
    }

    /// Mean free path $\lambda_{\text{mfp}} \approx \frac{\mu}{p}\sqrt{\frac{\pi R T}{2}}$.
    pub fn mean_free_path(self, prim: Primitive3D) -> f64 {
        let tau = self.relaxation_time(prim);
        tau * (0.5 * PI * self.gas_constant() * prim.temperature_tr).sqrt()
    }

    /// Kinetic collision time $\tau = \mu / p$ in seconds.
    pub fn relaxation_time(self, prim: Primitive3D) -> f64 {
        self.viscosity(prim.temperature_tr) / prim.pressure.max(1.0e-30)
    }

    /// Equilibrium mixture vibrational specific energy $e_v^{\text{eq}}(T)$ in J/kg.
    pub fn vibrational_energy_eq(self, temperature_k: f64) -> f64 {
        if !self.two_temperature || temperature_k <= 1.0e-6 {
            return 0.0;
        }
        let m_mix = self.composition.molar_mass_kg_mol().max(1.0e-12);
        let t = temperature_k;
        let mut ev = 0.0;
        for entry in self.composition.as_slice() {
            let y_i = entry.mole_fraction * entry.species.molar_mass_kg_mol() / m_mix;
            let r_i = UNIVERSAL_GAS_CONSTANT_J_MOL_K / entry.species.molar_mass_kg_mol();
            for &(theta_v, deg) in species_vib_modes(entry.species) {
                let x = (theta_v / t).min(400.0);
                if x < 100.0 {
                    ev += y_i * deg * r_i * theta_v / (x.exp() - 1.0).max(1.0e-30);
                }
            }
        }
        ev
    }

    /// Inverts equilibrium $e_v^{\text{eq}}(T_v) = e_v$ via bounded bisection + Newton steps.
    pub fn vibrational_temperature(self, e_v: f64, fallback_t: f64) -> f64 {
        if !self.two_temperature || e_v <= 1.0e-12 || self.vibrational_energy_eq(5_000.0) <= 0.0 {
            return fallback_t;
        }
        let mut lo = 1.0_f64;
        let mut hi = 60_000.0_f64;
        if e_v <= self.vibrational_energy_eq(lo) {
            return lo;
        }
        if e_v >= self.vibrational_energy_eq(hi) {
            return hi;
        }
        for _ in 0..44 {
            let mid = 0.5 * (lo + hi);
            if self.vibrational_energy_eq(mid) < e_v {
                lo = mid;
            } else {
                hi = mid;
            }
            if (hi - lo) <= 1.0e-7 * mid {
                return mid;
            }
        }
        0.5 * (lo + hi)
    }

    /// Landau-Teller / Millikan-White vibrational relaxation time $\tau_v(p, T)$ in seconds.
    pub fn landau_teller_tau_v(self, pressure_pa: f64, temperature_k: f64) -> f64 {
        let p_atm = (pressure_pa / 101_325.0).max(1.0e-15);
        let t = temperature_k.clamp(100.0, 40_000.0);
        let mu_col = (0.5 * self.composition.molar_mass_kg_mol() * 1_000.0).max(1.0);
        let theta_v = self.dominant_theta_v();
        let a = 1.16e-3 * mu_col.sqrt() * theta_v.powf(4.0 / 3.0);
        let b = 0.015 * mu_col.powf(0.25);
        let exponent = (a * (t.powf(-1.0 / 3.0) - b) - 18.42).clamp(-60.0, 60.0);
        (exponent.exp() / p_atm).clamp(1.0e-12, 10.0)
    }

    /// Converts primitive variables to conservative vector `[rho, rho*u, rho*v, rho*w, rho*E, rho*e_v]`.
    pub fn conservative(self, prim: Primitive3D) -> Conserved3D {
        let r = self.gas_constant();
        let g = self.gamma_tr(prim.temperature_tr);
        let ke = 0.5
            * prim.density
            * (prim.velocity[0] * prim.velocity[0]
                + prim.velocity[1] * prim.velocity[1]
                + prim.velocity[2] * prim.velocity[2]);
        let ev = if self.two_temperature {
            prim.density * self.vibrational_energy_eq(prim.temperature_v)
        } else {
            0.0
        };
        let e_tr = prim.density * r * prim.temperature_tr / (g - 1.0);
        [
            prim.density,
            prim.density * prim.velocity[0],
            prim.density * prim.velocity[1],
            prim.density * prim.velocity[2],
            e_tr + ev + ke,
            ev,
        ]
    }

    /// Recovers [`Primitive3D`] from [`Conserved3D`], rejecting non-finite or non-positive states.
    pub fn primitive(self, w: Conserved3D, cell: usize) -> Result<Primitive3D, CfdError> {
        if w.iter().any(|v| !v.is_finite()) || w[0] <= 0.0 {
            return Err(CfdError::State {
                cell,
                density: w[0],
                pressure: 0.0,
            });
        }
        let inv_rho = 1.0 / w[0];
        let vel = [w[1] * inv_rho, w[2] * inv_rho, w[3] * inv_rho];
        let ke = 0.5 * w[0] * (vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]);
        let rho_ev = if self.two_temperature {
            w[5].max(0.0)
        } else {
            0.0
        };
        let rho_e_tr = w[4] - ke - rho_ev;
        let r = self.gas_constant();
        let g = self.gamma_tr(self.ref_temperature_k);
        let t_tr = rho_e_tr * (g - 1.0) / (w[0] * r);
        let p = (g - 1.0) * rho_e_tr;
        if !p.is_finite() || p <= 0.0 || !t_tr.is_finite() || t_tr <= 0.0 {
            return Err(CfdError::State {
                cell,
                density: w[0],
                pressure: p,
            });
        }
        let t_v = if self.two_temperature {
            self.vibrational_temperature(rho_ev * inv_rho, t_tr)
        } else {
            t_tr
        };
        Ok(Primitive3D {
            density: w[0],
            velocity: vel,
            pressure: p,
            temperature_tr: t_tr,
            temperature_v: t_v,
        })
    }

    /// Applies unconditionally positive coupled point-implicit Landau-Teller V-T relaxation over `dt`.
    pub fn relax_vibrational_point_implicit(
        self,
        mut w: Conserved3D,
        dt: f64,
        cell: usize,
    ) -> Result<Conserved3D, CfdError> {
        if !self.two_temperature || dt <= 0.0 {
            return Ok(w);
        }
        let prim = self.primitive(w, cell)?;
        let tau_v = self.landau_teller_tau_v(prim.pressure, prim.temperature_tr);
        let ke = 0.5 * (w[1] * w[1] + w[2] * w[2] + w[3] * w[3]) / w[0];
        let e_tot_int = (w[4] - ke) / w[0];
        let r = self.gas_constant();
        let g = self.gamma_tr(prim.temperature_tr);
        // Solve coupled energy balance e_tr(T_eq) + e_v(T_eq) = e_tot_int so e_tr never goes negative.
        let mut lo = 1.0_f64;
        let mut hi = 60_000.0_f64;
        for _ in 0..36 {
            let mid = 0.5 * (lo + hi);
            let f_mid = r * mid / (g - 1.0) + self.vibrational_energy_eq(mid);
            if f_mid < e_tot_int {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let t_eq = 0.5 * (lo + hi);
        let ev_eq = w[0] * self.vibrational_energy_eq(t_eq);
        let ratio = dt / tau_v;
        w[5] = (w[5] + ratio * ev_eq) / (1.0 + ratio);
        Ok(w)
    }

    fn dominant_theta_v(self) -> f64 {
        let mut best_theta = 3_000.0;
        let mut best_frac = -1.0;
        for entry in self.composition.as_slice() {
            if let Some(&(theta, _)) = species_vib_modes(entry.species).first()
                && entry.mole_fraction > best_frac
            {
                best_frac = entry.mole_fraction;
                best_theta = theta;
            }
        }
        best_theta
    }
}

fn species_rotational_dof(sp: GasSpecies) -> f64 {
    match sp {
        GasSpecies::AtomicO
        | GasSpecies::Ar
        | GasSpecies::He
        | GasSpecies::H
        | GasSpecies::AtomicN => 0.0,
        GasSpecies::CH4 | GasSpecies::H2O | GasSpecies::NH3 => 3.0,
        _ => 2.0,
    }
}

fn species_vib_modes(sp: GasSpecies) -> &'static [(f64, f64)] {
    match sp {
        GasSpecies::N2 => &[(3_395.0, 1.0)],
        GasSpecies::O2 => &[(2_274.0, 1.0)],
        GasSpecies::NO => &[(2_719.0, 1.0)],
        GasSpecies::CO => &[(3_122.0, 1.0)],
        GasSpecies::CO2 => &[(960.0, 2.0), (1_997.0, 1.0), (3_382.0, 1.0)],
        GasSpecies::CH4 => &[(1_880.0, 3.0), (4_250.0, 4.0)],
        GasSpecies::H2 => &[(6_332.0, 1.0)],
        GasSpecies::H2O => &[(2_295.0, 1.0), (5_262.0, 2.0)],
        GasSpecies::SO2 => &[(745.0, 1.0), (1_656.0, 1.0), (1_959.0, 1.0)],
        GasSpecies::NH3 => &[(1_368.0, 1.0), (4_800.0, 3.0)],
        _ => &[],
    }
}
