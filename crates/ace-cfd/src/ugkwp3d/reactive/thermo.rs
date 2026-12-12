use mbd_core::{GasSpecies, UNIVERSAL_GAS_CONSTANT_J_MOL_K};
use serde::{Deserialize, Serialize};

use crate::CfdError;

/// Maximum number of transported reactive chemical species per cell.
pub const MAX_REACTIVE_SPECIES: usize = 10;

/// Conservative multi-species state `[rho, rho*u, rho*v, rho*w, rho*E, rho*Y_k]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReactiveConserved {
    /// Mixture mass density $\rho$ in $\text{kg/m}^3$.
    pub mass: f64,
    /// Cartesian momentum density `[rho*u, rho*v, rho*w]` in $\text{kg/(m}^2\cdot\text{s)}$.
    pub momentum: [f64; 3],
    /// Total sensible + chemical formation energy density $\rho E$ in $\text{J/m}^3$.
    pub total_energy: f64,
    /// Partial species mass densities $\rho Y_k$ in $\text{kg/m}^3$ (sum equals `mass`).
    pub species_rho: [f64; MAX_REACTIVE_SPECIES],
}

impl ReactiveConserved {
    /// Zero state.
    pub const ZERO: Self = Self {
        mass: 0.0,
        momentum: [0.0; 3],
        total_energy: 0.0,
        species_rho: [0.0; MAX_REACTIVE_SPECIES],
    };

    /// Adds scaled `rhs` (`self += scale * rhs`).
    pub fn add_scaled(&mut self, rhs: &Self, scale: f64) {
        self.mass += scale * rhs.mass;
        self.momentum[0] += scale * rhs.momentum[0];
        self.momentum[1] += scale * rhs.momentum[1];
        self.momentum[2] += scale * rhs.momentum[2];
        self.total_energy += scale * rhs.total_energy;
        for (s, r) in self.species_rho.iter_mut().zip(rhs.species_rho.iter()) {
            *s += scale * *r;
        }
    }
}

/// Primitive multi-species state in SI units.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReactivePrimitive {
    /// Mixture density $\rho$ in $\text{kg/m}^3$.
    pub density: f64,
    /// Velocity `[u, v, w]` in m/s.
    pub velocity: [f64; 3],
    /// Static pressure $p$ in Pa.
    pub pressure: f64,
    /// Static temperature $T$ in K.
    pub temperature_k: f64,
    /// Normalized species mass fractions $Y_k$ (sum equals 1.0 over active species).
    pub mass_fractions: [f64; MAX_REACTIVE_SPECIES],
}

/// NASA-7 thermally perfect reacting gas mixture backed by `mbd_core::GasSpecies`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReactiveMixture {
    /// Active species table.
    pub species: [Option<GasSpecies>; MAX_REACTIVE_SPECIES],
    /// Number of active species (`1..=MAX_REACTIVE_SPECIES`).
    pub num_species: usize,
    /// Index of primary fuel species (used by two-step kinetics and injectors).
    pub fuel_index: usize,
    /// Index of primary oxidizer species (`O2`).
    pub oxidizer_index: usize,
}

impl ReactiveMixture {
    /// 4-species $\text{H}_2/\text{Air}$ detonation mixture `[H2, O2, H2O, N2]`.
    pub const fn two_step_h2_air() -> Self {
        let mut species = [None; MAX_REACTIVE_SPECIES];
        species[0] = Some(GasSpecies::H2);
        species[1] = Some(GasSpecies::O2);
        species[2] = Some(GasSpecies::H2O);
        species[3] = Some(GasSpecies::N2);
        Self {
            species,
            num_species: 4,
            fuel_index: 0,
            oxidizer_index: 1,
        }
    }

    /// 5-species $\text{CH}_4/\text{O}_2/\text{N}_2$ detonation mixture `[CH4, O2, CO2, H2O, N2]`.
    pub const fn two_step_ch4_o2() -> Self {
        let mut species = [None; MAX_REACTIVE_SPECIES];
        species[0] = Some(GasSpecies::CH4);
        species[1] = Some(GasSpecies::O2);
        species[2] = Some(GasSpecies::CO2);
        species[3] = Some(GasSpecies::H2O);
        species[4] = Some(GasSpecies::N2);
        Self {
            species,
            num_species: 5,
            fuel_index: 0,
            oxidizer_index: 1,
        }
    }

    /// 7-species Evans–Schexnayder $\text{H}_2/\text{O}_2/\text{N}_2$ finite-rate mixture
    /// `[H2, O2, H, O, OH, H2O, N2]`.
    pub const fn h2_air_7sp() -> Self {
        let mut species = [None; MAX_REACTIVE_SPECIES];
        species[0] = Some(GasSpecies::H2);
        species[1] = Some(GasSpecies::O2);
        species[2] = Some(GasSpecies::H);
        species[3] = Some(GasSpecies::AtomicO);
        species[4] = Some(GasSpecies::OH);
        species[5] = Some(GasSpecies::H2O);
        species[6] = Some(GasSpecies::N2);
        Self {
            species,
            num_species: 7,
            fuel_index: 0,
            oxidizer_index: 1,
        }
    }

    /// 6-species skeletal $\text{CH}_4/\text{O}_2/\text{N}_2$ mixture
    /// `[CH4, O2, CO, CO2, H2O, N2]`.
    pub const fn ch4_o2_6sp() -> Self {
        let mut species = [None; MAX_REACTIVE_SPECIES];
        species[0] = Some(GasSpecies::CH4);
        species[1] = Some(GasSpecies::O2);
        species[2] = Some(GasSpecies::CO);
        species[3] = Some(GasSpecies::CO2);
        species[4] = Some(GasSpecies::H2O);
        species[5] = Some(GasSpecies::N2);
        Self {
            species,
            num_species: 6,
            fuel_index: 0,
            oxidizer_index: 1,
        }
    }

    /// Builds a normalized mass-fraction array from `(GasSpecies, mole_fraction)` pairs.
    pub fn mass_fractions_from_moles(
        &self,
        moles: &[(GasSpecies, f64)],
    ) -> [f64; MAX_REACTIVE_SPECIES] {
        let mut mass_raw = [0.0_f64; MAX_REACTIVE_SPECIES];
        let mut total = 0.0;
        for i in 0..self.num_species {
            if let Some(sp) = self.species[i] {
                let chi: f64 = moles
                    .iter()
                    .filter(|(s, _)| *s == sp)
                    .map(|(_, x)| *x)
                    .sum();
                let m = chi.max(0.0) * sp.molar_mass_kg_mol();
                mass_raw[i] = m;
                total += m;
            }
        }
        if total > 1.0e-30 {
            for m in mass_raw.iter_mut().take(self.num_species) {
                *m /= total;
            }
        } else {
            mass_raw[0] = 1.0;
        }
        mass_raw
    }

    /// Mixture specific gas constant $R_{\text{mix}}(Y)$ in $\text{J}/(\text{kg}\cdot\text{K})$.
    pub fn specific_gas_constant(&self, y: &[f64; MAX_REACTIVE_SPECIES]) -> f64 {
        let mut r = 0.0;
        for i in 0..self.num_species {
            if let Some(sp) = self.species[i] {
                r += y[i].max(0.0) * (UNIVERSAL_GAS_CONSTANT_J_MOL_K / sp.molar_mass_kg_mol());
            }
        }
        r.max(50.0)
    }

    /// Mass-weighted mixture specific enthalpy $h(T, Y)$ in J/kg (includes formation enthalpy).
    pub fn enthalpy(&self, t_k: f64, y: &[f64; MAX_REACTIVE_SPECIES]) -> f64 {
        let mut h = 0.0;
        for i in 0..self.num_species {
            if let Some(sp) = self.species[i] {
                h += y[i].max(0.0) * sp.specific_enthalpy_j_kg(t_k);
            }
        }
        h
    }

    /// Mass-weighted mixture internal energy $u(T, Y)$ in J/kg.
    pub fn internal_energy(&self, t_k: f64, y: &[f64; MAX_REACTIVE_SPECIES]) -> f64 {
        let mut u = 0.0;
        for i in 0..self.num_species {
            if let Some(sp) = self.species[i] {
                u += y[i].max(0.0) * sp.specific_internal_energy_j_kg(t_k);
            }
        }
        u
    }

    /// Mass-weighted mixture constant-pressure heat capacity $c_p(T, Y)$ in J/(kg·K).
    pub fn cp(&self, t_k: f64, y: &[f64; MAX_REACTIVE_SPECIES]) -> f64 {
        let mut cp = 0.0;
        for i in 0..self.num_species {
            if let Some(sp) = self.species[i] {
                cp += y[i].max(0.0) * sp.specific_cp_j_kg_k(t_k);
            }
        }
        cp.max(250.0)
    }

    /// Mass-weighted mixture constant-volume heat capacity $c_v(T, Y)$ in J/(kg·K).
    pub fn cv(&self, t_k: f64, y: &[f64; MAX_REACTIVE_SPECIES]) -> f64 {
        let r = self.specific_gas_constant(y);
        (self.cp(t_k, y) - r).max(150.0)
    }

    /// Adiabatic index $\gamma(T, Y) = c_p / c_v$.
    pub fn gamma(&self, t_k: f64, y: &[f64; MAX_REACTIVE_SPECIES]) -> f64 {
        let r = self.specific_gas_constant(y);
        let cp = self.cp(t_k, y);
        (cp / (cp - r).max(0.1 * cp)).clamp(1.05, 1.67)
    }

    /// Frozen acoustic speed $a = \sqrt{\gamma R T}$ in m/s.
    pub fn sound_speed(&self, prim: &ReactivePrimitive) -> f64 {
        let g = self.gamma(prim.temperature_k, &prim.mass_fractions);
        (g * prim.pressure.max(1.0) / prim.density.max(1.0e-12)).sqrt()
    }

    /// Mixture dynamic viscosity $\mu(T, Y)$ in Pa·s via Wilke/mass-weighted Sutherland law.
    pub fn viscosity(&self, t_k: f64, y: &[f64; MAX_REACTIVE_SPECIES]) -> f64 {
        let mut mu = 0.0;
        for i in 0..self.num_species {
            if let Some(sp) = self.species[i] {
                mu += y[i].max(0.0) * sp.sutherland_viscosity_pa_s(t_k);
            }
        }
        mu.max(1.0e-7)
    }

    /// Mixture thermal conductivity $\kappa(T, Y)$ in W/(m·K).
    pub fn thermal_conductivity(&self, t_k: f64, y: &[f64; MAX_REACTIVE_SPECIES]) -> f64 {
        let mut k = 0.0;
        for i in 0..self.num_species {
            if let Some(sp) = self.species[i] {
                k += y[i].max(0.0) * sp.thermal_conductivity_w_m_k(t_k);
            }
        }
        k.max(1.0e-5)
    }

    /// Converts primitive state into conservative state.
    pub fn conserved(&self, prim: &ReactivePrimitive) -> ReactiveConserved {
        let rho = prim.density.max(1.0e-12);
        let v = prim.velocity;
        let ke = 0.5 * (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
        let u_int = self.internal_energy(prim.temperature_k, &prim.mass_fractions);
        let mut species_rho = [0.0; MAX_REACTIVE_SPECIES];
        for i in 0..self.num_species {
            species_rho[i] = rho * prim.mass_fractions[i].max(0.0);
        }
        ReactiveConserved {
            mass: rho,
            momentum: [rho * v[0], rho * v[1], rho * v[2]],
            total_energy: rho * (u_int + ke),
            species_rho,
        }
    }

    /// Recovers normalized primitive state from `conserved` using safeguarded Newton $T(e, Y)$.
    pub fn primitive(
        &self,
        cons: &ReactiveConserved,
        cell: usize,
    ) -> Result<ReactivePrimitive, CfdError> {
        if !cons.mass.is_finite() || cons.mass <= 1.0e-12 || !cons.total_energy.is_finite() {
            return Err(CfdError::Configuration(format!(
                "non-physical reactive density/energy in cell {cell}: rho={}, rhoE={}",
                cons.mass, cons.total_energy
            )));
        }
        let inv_rho = 1.0 / cons.mass;
        let velocity = [
            cons.momentum[0] * inv_rho,
            cons.momentum[1] * inv_rho,
            cons.momentum[2] * inv_rho,
        ];
        let mut y = [0.0_f64; MAX_REACTIVE_SPECIES];
        let mut y_sum = 0.0;
        for i in 0..self.num_species {
            let yi = (cons.species_rho[i] * inv_rho).max(0.0);
            y[i] = yi;
            y_sum += yi;
        }
        if y_sum > 1.0e-15 {
            for yi in y.iter_mut().take(self.num_species) {
                *yi /= y_sum;
            }
        } else {
            y[0] = 1.0;
        }
        let ke = 0.5
            * (velocity[0] * velocity[0] + velocity[1] * velocity[1] + velocity[2] * velocity[2]);
        let target_u = cons.total_energy * inv_rho - ke;
        let mut t_k = 1_200.0_f64;
        for _ in 0..20 {
            let u_t = self.internal_energy(t_k, &y);
            let res = u_t - target_u;
            if res.abs() < 1.0e-4 * self.cv(t_k, &y) {
                break;
            }
            let cv_t = self.cv(t_k, &y);
            let dt = (res / cv_t).clamp(-400.0, 400.0);
            t_k = (t_k - dt).clamp(150.0, 6_000.0);
        }
        let r_mix = self.specific_gas_constant(&y);
        let pressure = (cons.mass * r_mix * t_k).max(1.0);
        Ok(ReactivePrimitive {
            density: cons.mass,
            velocity,
            pressure,
            temperature_k: t_k,
            mass_fractions: y,
        })
    }
}

/// Analytical Rankine–Hugoniot Chapman–Jouguet (CJ) and von Neumann detonation state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CjDetonationState {
    /// Analytical CJ detonation wave speed $D_{\text{CJ}}$ in m/s.
    pub wave_speed_m_s: f64,
    /// CJ sonic-plane static pressure $p_{\text{CJ}}$ in Pa.
    pub pressure_cj_pa: f64,
    /// Post-shock non-reacting von Neumann spike pressure $p_{\text{vN}}$ in Pa.
    pub pressure_vn_pa: f64,
    /// CJ burnt static temperature $T_{\text{CJ}}$ in K.
    pub temperature_cj_k: f64,
    /// CJ burnt density $\rho_{\text{CJ}}$ in $\text{kg/m}^3$.
    pub density_cj_kg_m3: f64,
}

/// Computes analytical Chapman–Jouguet and von Neumann spike states via NASA-7 Rankine–Hugoniot iteration.
pub fn compute_cj_detonation(
    mix: &ReactiveMixture,
    reactant_temp_k: f64,
    reactant_pressure_pa: f64,
    y_reactants: &[f64; MAX_REACTIVE_SPECIES],
    y_products: &[f64; MAX_REACTIVE_SPECIES],
) -> CjDetonationState {
    let r1 = mix.specific_gas_constant(y_reactants);
    let r2 = mix.specific_gas_constant(y_products);
    let g1 = mix.gamma(reactant_temp_k, y_reactants);
    let a1 = (g1 * r1 * reactant_temp_k).sqrt();
    let h1 = mix.enthalpy(reactant_temp_k, y_reactants);
    let rho1 = reactant_pressure_pa / (r1 * reactant_temp_k);

    let mut t_cj = 3_000.0_f64;
    let mut g2 = mix.gamma(t_cj, y_products);
    let mut m_cj = 5.0_f64;
    for _ in 0..25 {
        let h2_at_t1 = mix.enthalpy(reactant_temp_k, y_products);
        let q = (h1 - h2_at_t1).max(1.0e5);
        g2 = mix.gamma(t_cj, y_products);
        let b = (g2 * g2 - 1.0) * q / (a1 * a1);
        m_cj = (1.0 + b + (b * (2.0 + b)).sqrt()).sqrt();
        let d = m_cj * a1;
        let p2_p1 = (1.0 + g1 * m_cj * m_cj) / (1.0 + g2);
        let rho2_rho1 = (1.0 + g2) / (g2 + (1.0 / (m_cj * m_cj)));
        let p2 = reactant_pressure_pa * p2_p1;
        let rho2 = rho1 * rho2_rho1;
        t_cj = (p2 / (rho2 * r2)).clamp(1_000.0, 5_500.0);
        // Refine t_cj using exact stagnation enthalpy jump h2(t_cj) + 0.5*a2^2 = h1 + 0.5*D^2
        let target_h2 = h1 + 0.5 * d * d - 0.5 * g2 * r2 * t_cj;
        for _ in 0..8 {
            let res = mix.enthalpy(t_cj, y_products) - target_h2;
            let cp2 = mix.cp(t_cj, y_products);
            t_cj = (t_cj - (res / cp2).clamp(-300.0, 300.0)).clamp(1_000.0, 5_500.0);
        }
    }

    let d_cj = m_cj * a1;
    let p_cj = reactant_pressure_pa * (1.0 + g1 * m_cj * m_cj) / (1.0 + g2);
    let p_vn = reactant_pressure_pa * (1.0 + 2.0 * g1 / (g1 + 1.0) * (m_cj * m_cj - 1.0));
    let rho_cj = p_cj / (r2 * t_cj);
    CjDetonationState {
        wave_speed_m_s: d_cj,
        pressure_cj_pa: p_cj,
        pressure_vn_pa: p_vn,
        temperature_cj_k: t_cj,
        density_cj_kg_m3: rho_cj,
    }
}
