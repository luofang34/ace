use core::f64::consts::PI;
use serde::{Deserialize, Serialize};

use crate::CfdError;

/// Conservative 1D macroscopic vector `[rho, rho*u, rho*E]` in SI units.
pub type Macro1D = [f64; 3];

/// Primitive 1D gas state in SI units.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Primitive1D {
    /// Mass density in $\text{kg/m}^3$.
    pub density: f64,
    /// Bulk velocity in m/s.
    pub velocity: f64,
    /// Static pressure in Pa.
    pub pressure: f64,
}

/// Shakhov-BGK kinetic gas properties with variable-hard-sphere (VHS) viscosity.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KineticGas {
    /// Ratio of specific heats $\gamma > 1$ (and $\gamma < 3$ for 1D reduced model).
    pub gamma: f64,
    /// Specific gas constant $R$ in $\text{J}/(\text{kg}\cdot\text{K})$.
    pub gas_constant: f64,
    /// Prandtl number $\mathrm{Pr}$ (used by Shakhov heat-flux relaxation).
    pub prandtl: f64,
    /// Reference dynamic viscosity $\mu_{\text{ref}}$ in $\text{Pa}\cdot\text{s}$ at $T_{\text{ref}}$.
    pub ref_viscosity: f64,
    /// Reference temperature $T_{\text{ref}}$ in K.
    pub ref_temperature: f64,
    /// VHS temperature viscosity exponent $\omega$ (0.5 hard sphere, ~0.74–0.81 air/argon).
    pub omega: f64,
}

impl KineticGas {
    /// Standard dry air (`gamma = 1.4`, `Pr = 0.72`, `omega = 0.74`).
    pub fn air(ref_viscosity: f64, ref_temperature: f64) -> Self {
        Self {
            gamma: 1.4,
            gas_constant: 287.05,
            prandtl: 0.72,
            ref_viscosity,
            ref_temperature,
            omega: 0.74,
        }
    }

    /// Monatomic argon-like VHS gas (`gamma = 5/3`, `Pr = 2/3`, `omega = 0.81`).
    pub fn monatomic(gas_constant: f64, ref_viscosity: f64, ref_temperature: f64) -> Self {
        Self {
            gamma: 5.0 / 3.0,
            gas_constant,
            prandtl: 2.0 / 3.0,
            ref_viscosity,
            ref_temperature,
            omega: 0.81,
        }
    }

    /// Validates kinetic gas parameters.
    pub fn validate(self) -> Result<(), CfdError> {
        let ok = self.gamma.is_finite()
            && self.gamma > 1.0
            && self.gamma < 3.0
            && self.gas_constant.is_finite()
            && self.gas_constant > 0.0
            && self.prandtl.is_finite()
            && self.prandtl > 0.0
            && self.ref_viscosity.is_finite()
            && self.ref_viscosity > 0.0
            && self.ref_temperature.is_finite()
            && self.ref_temperature > 0.0
            && self.omega.is_finite()
            && (0.5..=1.0).contains(&self.omega);
        if ok {
            Ok(())
        } else {
            Err(CfdError::Configuration(
                "invalid KineticGas parameters (require 1 < gamma < 3, positive constants, 0.5 <= omega <= 1)".into(),
            ))
        }
    }

    /// Effective internal/transverse degrees of freedom $K = (3 - \gamma)/(\gamma - 1)$.
    pub fn internal_dof(self) -> f64 {
        (3.0 - self.gamma) / (self.gamma - 1.0)
    }

    /// Static temperature in K from primitive state.
    pub fn temperature(self, prim: Primitive1D) -> f64 {
        prim.pressure / (prim.density * self.gas_constant)
    }

    /// VHS dynamic viscosity in $\text{Pa}\cdot\text{s}$ at `temperature_k`.
    pub fn viscosity(self, temperature_k: f64) -> f64 {
        let t = temperature_k.max(1.0e-6);
        self.ref_viscosity * (t / self.ref_temperature).powf(self.omega)
    }

    /// Local BGK/Shakhov relaxation time $\tau = \mu / p$ in seconds.
    pub fn relaxation_time(self, prim: Primitive1D) -> f64 {
        let t = self.temperature(prim);
        self.viscosity(t) / prim.pressure.max(1.0e-30)
    }

    /// Local acoustic speed in m/s.
    pub fn sound_speed(self, prim: Primitive1D) -> f64 {
        (self.gamma * prim.pressure / prim.density).sqrt()
    }

    /// Mean free path $\lambda_{\text{mfp}} \approx \frac{\mu}{p}\sqrt{\frac{\pi R T}{2}}$.
    pub fn mean_free_path(self, prim: Primitive1D) -> f64 {
        let t = self.temperature(prim);
        self.relaxation_time(prim) * (0.5 * PI * self.gas_constant * t).sqrt()
    }

    /// Inverse temperature parameter $\lambda = \rho / (2 p) = 1 / (2 R T)$.
    pub fn lambda(self, prim: Primitive1D) -> f64 {
        0.5 * prim.density / prim.pressure
    }

    /// Converts primitive state to conservative `[rho, rho*u, rho*E]`.
    pub fn conservative(self, prim: Primitive1D) -> Macro1D {
        [
            prim.density,
            prim.density * prim.velocity,
            prim.pressure / (self.gamma - 1.0) + 0.5 * prim.density * prim.velocity * prim.velocity,
        ]
    }

    /// Recovers primitive variables from conservative vector, rejecting nonphysical states.
    pub fn primitive(self, w: Macro1D, cell: usize) -> Result<Primitive1D, CfdError> {
        let rho = w[0];
        let u = w[1] / rho;
        let e_int = w[2] - 0.5 * rho * u * u;
        let pressure = (self.gamma - 1.0) * e_int;
        if w.iter().any(|v| !v.is_finite()) || rho <= 0.0 || pressure <= 0.0 {
            return Err(CfdError::State {
                cell,
                density: rho,
                pressure,
            });
        }
        Ok(Primitive1D {
            density: rho,
            velocity: u,
            pressure,
        })
    }
}

/// Reduced Maxwellian distribution `(g_h, g_b)` at microscopic velocity `u_k`.
pub(crate) fn maxwellian_hb(prim: Primitive1D, gas: KineticGas, u_k: f64) -> (f64, f64) {
    let lambda = gas.lambda(prim);
    let c = u_k - prim.velocity;
    let gh = prim.density * (lambda / PI).sqrt() * (-lambda * c * c).exp();
    let gb = gh * (gas.internal_dof() / (2.0 * lambda));
    (gh, gb)
}

/// Reduced Shakhov equilibrium `(h+, b+)` restoring arbitrary Prandtl number.
pub(crate) fn shakhov_hb(
    prim: Primitive1D,
    gas: KineticGas,
    heat_flux: f64,
    u_k: f64,
) -> (f64, f64) {
    let (gh, gb) = maxwellian_hb(prim, gas, u_k);
    let lambda = gas.lambda(prim);
    let k_dof = gas.internal_dof();
    let denom = (k_dof + 3.0) * prim.pressure * (prim.pressure / prim.density);
    if denom <= 1.0e-30 {
        return (gh, gb);
    }
    let c = u_k - prim.velocity;
    let factor = (1.0 - gas.prandtl) * heat_flux * c / denom;
    let c2_2l = 2.0 * lambda * c * c;
    let h_plus = gh * (1.0 + factor * (c2_2l - 3.0));
    let b_plus = gb * (1.0 + factor * (c2_2l - 1.0));
    (h_plus, b_plus)
}

/// High-accuracy pure-Rust complementary error function `erfc(x)`.
pub(crate) fn erfc(x: f64) -> f64 {
    if x < 0.0 {
        return 2.0 - erfc(-x);
    }
    let z = x;
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let poly = t
        * (0.254_829_592
            + t * (-0.284_496_736
                + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    (poly * (-z * z).exp()).clamp(0.0, 2.0)
}

/// Full-space normalized velocity moments `<u^n>` for `n = 0..=6`.
pub(crate) fn moments_full(u0: f64, lambda: f64) -> [f64; 7] {
    let mut m = [0.0_f64; 7];
    m[0] = 1.0;
    m[1] = u0;
    let inv_2l = 0.5 / lambda;
    for n in 2..=6 {
        m[n] = u0 * m[n - 1] + (n - 1) as f64 * inv_2l * m[n - 2];
    }
    m
}

/// Positive half-space normalized velocity moments `<u^n>_{u > 0}` for `n = 0..=6`.
pub(crate) fn moments_half_pos(u0: f64, lambda: f64) -> [f64; 7] {
    if u0 >= 0.0 {
        let full = moments_full(u0, lambda);
        let neg = half_neg_tail(u0, lambda);
        std::array::from_fn(|n| full[n] - neg[n])
    } else {
        half_pos_tail(u0, lambda)
    }
}

/// Negative half-space normalized velocity moments `<u^n>_{u < 0}` for `n = 0..=6`.
pub(crate) fn moments_half_neg(u0: f64, lambda: f64) -> [f64; 7] {
    if u0 >= 0.0 {
        half_neg_tail(u0, lambda)
    } else {
        let full = moments_full(u0, lambda);
        let pos = half_pos_tail(u0, lambda);
        std::array::from_fn(|n| full[n] - pos[n])
    }
}

fn half_neg_tail(u0_nonneg: f64, lambda: f64) -> [f64; 7] {
    let pos = half_pos_tail(-u0_nonneg, lambda);
    [pos[0], -pos[1], pos[2], -pos[3], pos[4], -pos[5], pos[6]]
}

fn half_pos_tail(u0_nonpos: f64, lambda: f64) -> [f64; 7] {
    let s = lambda.sqrt();
    let z = -s * u0_nonpos;
    let e = (-z * z).exp();
    let mut m = [0.0_f64; 7];
    if z > 4.5 {
        // Direct asymptotic integral of u^n exp(-lambda*(u - u0)^2) for z = sqrt(lambda)*|u0| > 4.5
        // avoids u0*m[0] + e/sqrt(...) cancellation completely.
        let z2 = z * z;
        let inv_2z2 = 0.5 / z2;
        let sqrt_pi = PI.sqrt();
        let norm0 = e / (2.0 * sqrt_pi * z);
        // erfc(z) ~ e^(-z^2)/(sqrt(pi)*z) * sum (-1)^k (2k-1)!! / (2z^2)^k
        let erfc_z_over_2 =
            norm0 * (1.0 - inv_2z2 * (1.0 - inv_2z2 * (3.0 - inv_2z2 * (15.0 - 105.0 * inv_2z2))));
        m[0] = erfc_z_over_2;
        // For x >= 0, (u0 + x) -> use exact shifted moment identity: <c^1>_{c>z} = e/(2*sqrt(pi*lam))
        // so <u^1> = e/(2*sqrt(pi*lam)) * (1/(2 z^2) - 3/(4 z^4) + 15/(8 z^6) - 105/(16 z^8))
        let pre1 = e / (2.0 * sqrt_pi * s);
        m[1] = pre1 * inv_2z2 * (1.0 - inv_2z2 * (3.0 - inv_2z2 * (15.0 - 105.0 * inv_2z2)));
        let pre2 = pre1 / (s * 2.0 * z);
        m[2] = pre2 * inv_2z2 * (2.0 - inv_2z2 * (12.0 - inv_2z2 * (90.0 - 840.0 * inv_2z2)));
        let inv_2l = 0.5 / lambda;
        for n in 3..=6 {
            m[n] = (u0_nonpos * m[n - 1] + (n - 1) as f64 * inv_2l * m[n - 2]).max(0.0);
        }
    } else {
        m[0] = 0.5 * erfc(z);
        m[1] = (u0_nonpos * m[0] + 0.5 * e / (PI * lambda).sqrt()).max(0.0);
        let inv_2l = 0.5 / lambda;
        for n in 2..=6 {
            m[n] = u0_nonpos * m[n - 1] + (n - 1) as f64 * inv_2l * m[n - 2];
        }
    }
    m
}

/// Microscopic slope coefficients `[a1, a2, a3]` satisfying `rho * <a * psi> = dw`.
pub(crate) fn micro_slope(prim: Primitive1D, lambda: f64, k_dof: f64, dw: Macro1D) -> [f64; 3] {
    let inv_rho = 1.0 / prim.density;
    let b1 = dw[0] * inv_rho;
    let b2 = dw[1] * inv_rho;
    let b3 = dw[2] * inv_rho;
    let u = prim.velocity;
    let u2_int = u * u + 0.5 * (k_dof + 1.0) / lambda;
    let r2 = 2.0 * b3 - u2_int * b1;
    let r1 = b2 - u * b1;
    let a3 = (4.0 * lambda * lambda / (k_dof + 1.0)) * (r2 - 2.0 * u * r1);
    let a2 = 2.0 * lambda * r1 - u * a3;
    let a1 = b1 - u * a2 - 0.5 * u2_int * a3;
    [a1, a2, a3]
}

/// Contracts `rho0 * <u^pow * a * psi>_half` using moments `m[0..=6]` (requires `pow <= 2`).
pub(crate) fn moment_flux_a(
    rho0: f64,
    lambda: f64,
    k_dof: f64,
    a: [f64; 3],
    m: [f64; 7],
    pow: usize,
) -> Macro1D {
    let xi2 = 0.5 * k_dof / lambda;
    let xi4 = 0.25 * k_dof * (k_dof + 2.0) / (lambda * lambda);
    let i0 = rho0 * (a[0] * m[pow] + a[1] * m[pow + 1] + 0.5 * a[2] * (m[pow + 2] + xi2 * m[pow]));
    let i1 = rho0
        * (a[0] * m[pow + 1] + a[1] * m[pow + 2] + 0.5 * a[2] * (m[pow + 3] + xi2 * m[pow + 1]));
    let i2 = 0.5
        * rho0
        * (a[0] * (m[pow + 2] + xi2 * m[pow])
            + a[1] * (m[pow + 3] + xi2 * m[pow + 1])
            + 0.5 * a[2] * (m[pow + 4] + 2.0 * xi2 * m[pow + 2] + xi4 * m[pow]));
    [i0, i1, i2]
}

/// Evaluates `rho0 * <u^pow * psi>_half` (used for equilibrium flux and initial half-moments).
pub(crate) fn moment_base(rho0: f64, lambda: f64, k_dof: f64, m: [f64; 7], pow: usize) -> Macro1D {
    let xi2 = 0.5 * k_dof / lambda;
    [
        rho0 * m[pow],
        rho0 * m[pow + 1],
        0.5 * rho0 * (m[pow + 2] + xi2 * m[pow]),
    ]
}

/// Multiscale UGKS time-integration weights `(Mt1..Mt5)` with small-`dt/tau` Taylor guard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MultiscaleWeights {
    pub mt1: f64,
    pub mt2: f64,
    pub mt3: f64,
    pub mt4: f64,
    pub mt5: f64,
}

impl MultiscaleWeights {
    pub(crate) fn compute(dt: f64, tau: f64) -> Self {
        let tau = tau.max(1.0e-30);
        let x = dt / tau;
        if x < 1.0e-4 {
            let x2 = x * x;
            let x3 = x2 * x;
            let x4 = x2 * x2;
            Self {
                mt1: dt * (0.5 * x - x2 / 6.0 + x3 / 24.0 - x4 / 120.0),
                mt2: -dt * tau * (x2 / 6.0 - x3 / 12.0 + x4 / 40.0),
                mt3: dt * dt * (x / 6.0 - x2 / 24.0 + x3 / 120.0),
                mt4: dt * (1.0 - 0.5 * x + x2 / 6.0 - x3 / 24.0),
                mt5: -0.5 * dt * dt * (1.0 - (2.0 / 3.0) * x + 0.25 * x2 - x3 / 15.0),
            }
        } else {
            let e = (-x).exp();
            let one_minus_e = 1.0 - e;
            Self {
                mt1: dt - tau * one_minus_e,
                mt2: 2.0 * tau * tau * one_minus_e - tau * dt * (1.0 + e),
                mt3: 0.5 * dt * dt - tau * dt + tau * tau * one_minus_e,
                mt4: tau * one_minus_e,
                mt5: tau * dt * e - tau * tau * one_minus_e,
            }
        }
    }
}

/// Van Leer harmonic slope limiter returning limited delta per cell center.
pub(crate) fn van_leer_slope(dw_left: f64, dw_right: f64) -> f64 {
    if dw_left * dw_right <= 0.0 {
        return 0.0;
    }
    2.0 * dw_left * dw_right / (dw_left + dw_right)
}
