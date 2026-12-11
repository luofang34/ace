//! Equilibrium wall-modeled LES (WMLES) boundary layer laws: Spalding (1961) momentum
//! and Kader (1981) thermal wall functions with smooth Knudsen attenuation for rarefied walls.

use serde::{Deserialize, Serialize};

use super::super::thermo::{PlanetaryGas, Primitive3D};

/// Tunable constants for the equilibrium Spalding/Kader wall model.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WallModelConfig {
    /// von Kármán log-law constant ($\kappa \approx 0.41$).
    pub kappa: f64,
    /// Log-law intercept constant ($B \approx 5.2$).
    pub b_log: f64,
    /// Turbulent Prandtl number inside the boundary layer ($\mathrm{Pr}_t \approx 0.89$).
    pub pr_t: f64,
    /// Maximum safeguarded Newton iterations for Spalding inversion.
    pub max_newton_iters: usize,
}

impl Default for WallModelConfig {
    fn default() -> Self {
        Self {
            kappa: 0.41,
            b_log: 5.2,
            pr_t: 0.89,
            max_newton_iters: 24,
        }
    }
}

/// Resolved equilibrium wall-layer state at a wall or immersed-boundary face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallModelState {
    /// Friction velocity $u_\tau = \sqrt{\tau_w / \rho}$ in m/s.
    pub u_tau: f64,
    /// Wall-normal distance in viscous wall units $y^+ = \rho u_\tau d_n / \mu$.
    pub y_plus: f64,
    /// Dimensionless tangential speed $u^+ = U_t / u_\tau$.
    pub u_plus: f64,
    /// Modeled equilibrium wall shear stress magnitude $\tau_w$ in Pa.
    pub tau_w: f64,
    /// Effective wall-face viscosity $\mu_{w,\text{eff}}$ matching $\tau_w d_n / U_t$.
    pub mu_wall_eff: f64,
    /// Effective wall-face thermal conductivity $\kappa_{w,\text{eff}}$ from Kader (1981).
    pub kappa_wall_eff: f64,
}

/// Evaluates the equilibrium Spalding + Kader wall model for tangential speed `u_tan_mag` at distance `normal_dist`.
pub fn evaluate_equilibrium_wall_model(
    gas: PlanetaryGas,
    prim_c: Primitive3D,
    u_tan_mag: f64,
    normal_dist: f64,
    cfg: WallModelConfig,
) -> WallModelState {
    let rho = prim_c.density.max(1.0e-30);
    let d_n = normal_dist.max(1.0e-12);
    let mu_lam = gas.viscosity(prim_c.temperature_tr).max(1.0e-30);
    let pr = gas.prandtl(prim_c.temperature_tr).clamp(0.1, 2.0);
    let g = gas.gamma_tr(prim_c.temperature_tr).max(1.05);
    let cp = g * gas.gas_constant() / (g - 1.0);
    let kappa_lam = cp * mu_lam / pr;
    let re_y = (rho * u_tan_mag.abs() * d_n) / mu_lam;

    if re_y <= 1.0e-10 {
        return WallModelState {
            u_tau: 0.0,
            y_plus: 0.0,
            u_plus: 0.0,
            tau_w: 0.0,
            mu_wall_eff: mu_lam,
            kappa_wall_eff: kappa_lam,
        };
    }

    let u_plus = solve_spalding_u_plus(re_y, cfg.kappa, cfg.b_log, cfg.max_newton_iters);
    let u_tau = u_tan_mag.abs() / u_plus.max(1.0e-12);
    let y_plus = re_y / u_plus.max(1.0e-12);
    let tau_w_raw = rho * u_tau * u_tau;
    let mu_w_raw = (mu_lam * (y_plus / u_plus.max(1.0e-12))).max(mu_lam);

    // Kader (1981) + Jayatilleke P-function thermal wall law across sublayer, buffer, and log layer.
    let pr_t = cfg.pr_t.clamp(0.4, 1.5);
    let py = pr * y_plus;
    let gamma_k = (0.01 * py.powi(4)) / (1.0 + 5.0 * pr.powi(3) * y_plus);
    let pr_ratio = pr / pr_t;
    let p_jay = 9.24 * (pr_ratio.powf(0.75) - 1.0) * (1.0 + 0.28 * (-0.007 * pr_ratio).exp());
    let t_plus =
        py * (-gamma_k).exp() + pr_t * (u_plus + p_jay) * (-1.0 / gamma_k.max(1.0e-12)).exp();
    let kappa_w_raw = (kappa_lam * (py / t_plus.max(1.0e-12))).max(kappa_lam);

    // Smoothly attenuate turbulent wall augmentation back to laminar/slip when Kn_w >= 1e-3.
    let kn_w = gas.mean_free_path(prim_c) / d_n;
    let psi = (-((kn_w / 1.0e-3).powi(2))).exp();
    let mu_wall_eff = mu_lam + psi * (mu_w_raw - mu_lam).max(0.0);
    let kappa_wall_eff = kappa_lam + psi * (kappa_w_raw - kappa_lam).max(0.0);

    WallModelState {
        u_tau,
        y_plus,
        u_plus,
        tau_w: tau_w_raw * (mu_wall_eff / mu_w_raw.max(1.0e-30)),
        mu_wall_eff,
        kappa_wall_eff,
    }
}

/// Evaluates Spalding's law $y^+(u^+)$ and its derivative $dy^+/du^+$.
pub(crate) fn spalding_y_plus_and_deriv(u_plus: f64, kappa: f64, b_log: f64) -> (f64, f64) {
    let x = (kappa * u_plus).clamp(0.0, 100.0);
    let exp_neg_kb = (-kappa * b_log).exp();
    let ex = x.exp();
    let poly_y = ex - 1.0 - x - 0.5 * x * x - (1.0 / 6.0) * x * x * x;
    let poly_dy = ex - 1.0 - x - 0.5 * x * x;
    let y_plus = u_plus + exp_neg_kb * poly_y.max(0.0);
    let dy_du = 1.0 + kappa * exp_neg_kb * poly_dy.max(0.0);
    (y_plus, dy_du)
}

fn solve_spalding_u_plus(re_y: f64, kappa: f64, b_log: f64, max_iters: usize) -> f64 {
    let u_cap = (95.0 / kappa.max(0.1)).min(re_y.sqrt());
    let mut lo = 0.0_f64;
    let mut hi = u_cap;
    let mut u = if re_y <= 25.0 {
        u_cap
    } else {
        let log_guess = (1.0 / kappa) * (kappa * re_y).ln() + b_log;
        log_guess.clamp(1.0, u_cap)
    };

    for _ in 0..max_iters.max(12) {
        let (yp, dyp) = spalding_y_plus_and_deriv(u, kappa, b_log);
        let g = u * yp - re_y;
        if g.abs() <= 1.0e-11 * re_y.max(1.0) {
            break;
        }
        if g < 0.0 {
            lo = lo.max(u);
        } else {
            hi = hi.min(u);
        }
        let dg = yp + u * dyp;
        let next = if dg > 1.0e-30 {
            u - g / dg
        } else {
            0.5 * (lo + hi)
        };
        if next > lo && next < hi {
            u = next;
        } else {
            u = 0.5 * (lo + hi);
        }
        if (hi - lo).abs() <= 1.0e-12 * u.max(1.0) {
            break;
        }
    }
    u.max(1.0e-12)
}
