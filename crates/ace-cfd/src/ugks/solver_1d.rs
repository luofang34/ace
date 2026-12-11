use std::io::Write;

use serde::{Deserialize, Serialize};

use super::quadrature::VelocityGrid;
use super::shakhov::{
    KineticGas, Macro1D, MultiscaleWeights, Primitive1D, maxwellian_hb, micro_slope, moment_base,
    moment_flux_a, moments_full, moments_half_neg, moments_half_pos, shakhov_hb, van_leer_slope,
};
use crate::{CfdError, VtkError};

/// Boundary condition for 1D UGKS/UGKWP domain endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Boundary1D {
    /// Zero-gradient farfield outflow.
    Outflow,
    /// Diffuse Maxwellian isothermal wall with exact zero net mass flux.
    IsothermalWall {
        /// Wall temperature in K.
        temperature_k: f64,
        /// Tangential or normal wall velocity in m/s (use `0.0` for stationary wall).
        velocity_m_s: f64,
    },
    /// Periodic wrap-around boundary.
    Periodic,
}

/// Configuration for the deterministic 1D discrete-velocity UGKS solver.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ugks1DConfig {
    /// Total 1D domain length in metres.
    pub length_m: f64,
    /// Number of uniform spatial cells (`>= 4`).
    pub cells: usize,
    /// Courant number (`0 < cfl <= 0.9`), computed against `max(|u|, v_max)`.
    pub cfl: f64,
    /// Maximum discrete microscopic velocity magnitude in m/s.
    pub v_max_m_s: f64,
    /// Number of 4-point Gauss-Legendre panels on `[-v_max, +v_max]` (even, `>= 4`).
    pub velocity_panels: usize,
    /// Left domain boundary condition (`x = 0`).
    pub left_bc: Boundary1D,
    /// Right domain boundary condition (`x = length_m`).
    pub right_bc: Boundary1D,
}

/// Macroscopic snapshot produced by [`Ugks1DSolver`] or [`super::Ugkwp1DSolver`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ugks1DState {
    /// Spatial cell-center coordinates in metres.
    pub x_centers: Vec<f64>,
    /// Conservative variables `[rho, rho*u, rho*E]` per cell.
    pub macros: Vec<Macro1D>,
    /// Heat flux in $\text{W/m}^2$ per cell.
    pub heat_flux: Vec<f64>,
    /// Simulated physical time in seconds.
    pub time_s: f64,
    /// Total completed time steps.
    pub steps: usize,
}

/// Deterministic 1D Shakhov-BGK Unified Gas-Kinetic Scheme (UGKS) solver.
#[derive(Debug, Clone)]
pub struct Ugks1DSolver {
    config: Ugks1DConfig,
    gas: KineticGas,
    grid: VelocityGrid,
    dx: f64,
    macros: Vec<Macro1D>,
    h: Vec<f64>,
    b: Vec<f64>,
    heat_flux: Vec<f64>,
    time_s: f64,
    steps: usize,
}

impl Ugks1DSolver {
    /// Initializes a 1D UGKS solver at local Maxwellian equilibrium for `initial`.
    pub fn new(
        config: Ugks1DConfig,
        gas: KineticGas,
        initial: &[Primitive1D],
    ) -> Result<Self, CfdError> {
        gas.validate()?;
        if !config.length_m.is_finite()
            || config.length_m <= 0.0
            || config.cells < 4
            || !config.cfl.is_finite()
            || config.cfl <= 0.0
            || config.cfl > 0.9
        {
            return Err(CfdError::Configuration(
                "invalid Ugks1DConfig bounds".into(),
            ));
        }
        if initial.len() != config.cells {
            return Err(CfdError::Configuration(
                "initial primitive slice length must match config.cells".into(),
            ));
        }
        let grid = VelocityGrid::uniform_gauss_legendre(config.v_max_m_s, config.velocity_panels)?;
        let nv = grid.velocities.len();
        let dx = config.length_m / config.cells as f64;
        let mut macros = Vec::with_capacity(config.cells);
        let mut h = vec![0.0; config.cells * nv];
        let mut b = vec![0.0; config.cells * nv];

        for (i, &prim) in initial.iter().enumerate() {
            if !prim.density.is_finite()
                || prim.density <= 0.0
                || !prim.pressure.is_finite()
                || prim.pressure <= 0.0
                || !prim.velocity.is_finite()
            {
                return Err(CfdError::State {
                    cell: i,
                    density: prim.density,
                    pressure: prim.pressure,
                });
            }
            macros.push(gas.conservative(prim));
            for (k, &uk) in grid.velocities.iter().enumerate() {
                let (gh, gb) = maxwellian_hb(prim, gas, uk);
                h[i * nv + k] = gh;
                b[i * nv + k] = gb;
            }
        }
        Ok(Self {
            config,
            gas,
            grid,
            dx,
            macros,
            h,
            b,
            heat_flux: vec![0.0; config.cells],
            time_s: 0.0,
            steps: 0,
        })
    }

    /// Returns the spatial cell size $\Delta x$ in metres.
    pub fn dx(&self) -> f64 {
        self.dx
    }

    /// Returns a snapshot of the current macroscopic flow field.
    pub fn state(&self) -> Ugks1DState {
        let x_centers = (0..self.config.cells)
            .map(|i| (i as f64 + 0.5) * self.dx)
            .collect();
        Ugks1DState {
            x_centers,
            macros: self.macros.clone(),
            heat_flux: self.heat_flux.clone(),
            time_s: self.time_s,
            steps: self.steps,
        }
    }

    /// Returns kinetic gas properties.
    pub fn gas(&self) -> KineticGas {
        self.gas
    }

    /// Advances one CFL-limited (or `max_dt`-capped) multiscale UGKS step.
    pub fn step(&mut self, max_dt: Option<f64>) -> Result<f64, CfdError> {
        let n = self.config.cells;
        let nv = self.grid.velocities.len();
        let mut prims = Vec::with_capacity(n);
        let mut max_speed = self.grid.v_max;
        for (i, &w) in self.macros.iter().enumerate() {
            let p = self.gas.primitive(w, i)?;
            max_speed = max_speed.max(p.velocity.abs() + self.gas.sound_speed(p));
            prims.push(p);
        }
        let mut dt = self.config.cfl * self.dx / max_speed;
        if let Some(cap) = max_dt {
            dt = dt.min(cap);
        }
        if !dt.is_finite() || dt <= 0.0 {
            return Err(CfdError::Configuration(
                "non-positive UGKS time step".into(),
            ));
        }

        let (sh, sb) = self.reconstruct_micro_slopes();
        let mut f_macro = vec![[0.0_f64; 3]; n + 1];
        let mut f_h = vec![0.0_f64; (n + 1) * nv];
        let mut f_b = vec![0.0_f64; (n + 1) * nv];

        for face in 1..n {
            let (fm, fh_slice, fb_slice) = self.interior_face_flux(face - 1, face, dt, &sh, &sb)?;
            f_macro[face] = fm;
            f_h[face * nv..(face + 1) * nv].copy_from_slice(&fh_slice);
            f_b[face * nv..(face + 1) * nv].copy_from_slice(&fb_slice);
        }
        self.boundary_fluxes(dt, &prims, &sh, &sb, &mut f_macro, &mut f_h, &mut f_b)?;

        let old_taus: Vec<f64> = prims.iter().map(|&p| self.gas.relaxation_time(p)).collect();
        self.update_cells(dt, &prims, &old_taus, &f_macro, &f_h, &f_b)?;
        self.time_s += dt;
        self.steps = self.steps.wrapping_add(1);
        Ok(dt)
    }

    /// Advances the solver until `target_time_s` (bounded by `max_steps`).
    pub fn advance_to(
        &mut self,
        target_time_s: f64,
        max_steps: usize,
    ) -> Result<Ugks1DState, CfdError> {
        if !target_time_s.is_finite() || target_time_s < self.time_s {
            return Err(CfdError::Configuration("invalid target_time_s".into()));
        }
        for _ in 0..max_steps {
            let rem = target_time_s - self.time_s;
            if rem <= 1.0e-15 {
                break;
            }
            self.step(Some(rem))?;
        }
        Ok(self.state())
    }

    /// Writes the 1D spatial profile as a VTK `PolyData` (`.vtp`) polyline.
    pub fn write_profile_vtp<W: Write>(&self, writer: &mut W) -> Result<(), VtkError> {
        super::vtk::write_ugks_profile_vtp(&self.state(), self.gas, self.config.length_m, writer)
    }

    fn reconstruct_micro_slopes(&self) -> (Vec<f64>, Vec<f64>) {
        let n = self.config.cells;
        let nv = self.grid.velocities.len();
        let mut sh = vec![0.0; n * nv];
        let mut sb = vec![0.0; n * nv];
        for i in 1..n.saturating_sub(1) {
            for k in 0..nv {
                let dhl = (self.h[i * nv + k] - self.h[(i - 1) * nv + k]) / self.dx;
                let dhr = (self.h[(i + 1) * nv + k] - self.h[i * nv + k]) / self.dx;
                sh[i * nv + k] = van_leer_slope(dhl, dhr);
                let dbl = (self.b[i * nv + k] - self.b[(i - 1) * nv + k]) / self.dx;
                let dbr = (self.b[(i + 1) * nv + k] - self.b[i * nv + k]) / self.dx;
                sb[i * nv + k] = van_leer_slope(dbl, dbr);
            }
        }
        (sh, sb)
    }

    fn interior_face_flux(
        &self,
        left: usize,
        right: usize,
        dt: f64,
        sh: &[f64],
        sb: &[f64],
    ) -> Result<(Macro1D, Vec<f64>, Vec<f64>), CfdError> {
        let nv = self.grid.velocities.len();
        let mut h0 = vec![0.0; nv];
        let mut b0 = vec![0.0; nv];
        let mut hx = vec![0.0; nv];
        let mut bx = vec![0.0; nv];
        let mut w0 = [0.0; 3];

        for k in 0..nv {
            let uk = self.grid.velocities[k];
            let wk = self.grid.weights[k];
            let (hk, bk, sh_k, sb_k) = if uk >= 0.0 {
                (
                    self.h[left * nv + k] + 0.5 * self.dx * sh[left * nv + k],
                    self.b[left * nv + k] + 0.5 * self.dx * sb[left * nv + k],
                    sh[left * nv + k],
                    sb[left * nv + k],
                )
            } else {
                (
                    self.h[right * nv + k] - 0.5 * self.dx * sh[right * nv + k],
                    self.b[right * nv + k] - 0.5 * self.dx * sb[right * nv + k],
                    sh[right * nv + k],
                    sb[right * nv + k],
                )
            };
            h0[k] = hk;
            b0[k] = bk;
            hx[k] = sh_k;
            bx[k] = sb_k;
            w0[0] += wk * hk;
            w0[1] += wk * uk * hk;
            w0[2] += 0.5 * wk * (uk * uk * hk + bk);
        }

        let prim0 = self.gas.primitive(w0, left)?;
        let q0 = self.compute_heat_flux(&h0, &b0, prim0.velocity);
        let tau0 = self.gas.relaxation_time(prim0);
        let mw = MultiscaleWeights::compute(dt, tau0);
        let lam = self.gas.lambda(prim0);
        let k_dof = self.gas.internal_dof();

        let wl_cell = self.macros[left];
        let wr_cell = self.macros[right];
        let dw_l = std::array::from_fn(|c| (w0[c] - wl_cell[c]) / (0.5 * self.dx));
        let dw_r = std::array::from_fn(|c| (wr_cell[c] - w0[c]) / (0.5 * self.dx));
        let a_l = micro_slope(prim0, lam, k_dof, dw_l);
        let a_r = micro_slope(prim0, lam, k_dof, dw_r);

        let m_full = moments_full(prim0.velocity, lam);
        let m_pos = moments_half_pos(prim0.velocity, lam);
        let m_neg = moments_half_neg(prim0.velocity, lam);

        let fa_l1 = moment_flux_a(prim0.density, lam, k_dof, a_l, m_pos, 1);
        let fa_r1 = moment_flux_a(prim0.density, lam, k_dof, a_r, m_neg, 1);
        let dw_dt = std::array::from_fn(|c| -(fa_l1[c] + fa_r1[c]));
        let a_t = micro_slope(prim0, lam, k_dof, dw_dt);

        let f_g0 = moment_base(prim0.density, lam, k_dof, m_full, 1);
        let fa_l2 = moment_flux_a(prim0.density, lam, k_dof, a_l, m_pos, 2);
        let fa_r2 = moment_flux_a(prim0.density, lam, k_dof, a_r, m_neg, 2);
        let fa_t1 = moment_flux_a(prim0.density, lam, k_dof, a_t, m_full, 1);

        let mut f_macro = std::array::from_fn(|c| {
            mw.mt1 * f_g0[c] + mw.mt2 * (fa_l2[c] + fa_r2[c]) + mw.mt3 * fa_t1[c]
        });

        let mut fh = vec![0.0; nv];
        let mut fb = vec![0.0; nv];
        let k_xi4 = 0.25 * k_dof * (k_dof + 2.0) / (lam * lam);
        for k in 0..nv {
            let uk = self.grid.velocities[k];
            let wk = self.grid.weights[k];
            let (gh0, gb0) = maxwellian_hb(prim0, self.gas, uk);
            let (hs0, bs0) = shakhov_hb(prim0, self.gas, q0, uk);
            let a_dir = if uk >= 0.0 { a_l } else { a_r };
            let poly_dir = a_dir[0] + a_dir[1] * uk + 0.5 * a_dir[2] * uk * uk;
            let ah = poly_dir * gh0 + 0.5 * a_dir[2] * gb0;
            let ab = poly_dir * gb0 + 0.5 * a_dir[2] * k_xi4 * gh0;
            let poly_t = a_t[0] + a_t[1] * uk + 0.5 * a_t[2] * uk * uk;
            let ath = poly_t * gh0 + 0.5 * a_t[2] * gb0;
            let atb = poly_t * gb0 + 0.5 * a_t[2] * k_xi4 * gh0;

            let f_hk = mw.mt1 * uk * hs0
                + mw.mt2 * uk * uk * ah
                + mw.mt3 * uk * ath
                + mw.mt4 * uk * h0[k]
                + mw.mt5 * uk * uk * hx[k];
            let f_bk = mw.mt1 * uk * bs0
                + mw.mt2 * uk * uk * ab
                + mw.mt3 * uk * atb
                + mw.mt4 * uk * b0[k]
                + mw.mt5 * uk * uk * bx[k];
            fh[k] = f_hk;
            fb[k] = f_bk;

            let d_hk = mw.mt4 * uk * h0[k] + mw.mt5 * uk * uk * hx[k] + mw.mt1 * uk * (hs0 - gh0);
            let d_bk = mw.mt4 * uk * b0[k] + mw.mt5 * uk * uk * bx[k] + mw.mt1 * uk * (bs0 - gb0);
            f_macro[0] += wk * d_hk;
            f_macro[1] += wk * uk * d_hk;
            f_macro[2] += 0.5 * wk * (uk * uk * d_hk + d_bk);
        }
        Ok((f_macro, fh, fb))
    }

    #[allow(clippy::too_many_arguments)]
    fn boundary_fluxes(
        &self,
        dt: f64,
        _prims: &[Primitive1D],
        sh: &[f64],
        sb: &[f64],
        f_macro: &mut [Macro1D],
        f_h: &mut [f64],
        f_b: &mut [f64],
    ) -> Result<(), CfdError> {
        let n = self.config.cells;
        let nv = self.grid.velocities.len();
        if matches!(
            (self.config.left_bc, self.config.right_bc),
            (Boundary1D::Periodic, Boundary1D::Periodic)
        ) {
            let (fm, fh_p, fb_p) = self.interior_face_flux(n - 1, 0, dt, sh, sb)?;
            f_macro[0] = fm;
            f_macro[n] = fm;
            f_h[..nv].copy_from_slice(&fh_p);
            f_h[n * nv..(n + 1) * nv].copy_from_slice(&fh_p);
            f_b[..nv].copy_from_slice(&fb_p);
            f_b[n * nv..(n + 1) * nv].copy_from_slice(&fb_p);
            return Ok(());
        }
        super::boundary_1d::apply_endpoint_flux(
            self.gas,
            &self.grid,
            self.dx,
            true,
            self.config.left_bc,
            0,
            dt,
            &self.h,
            &self.b,
            sh,
            sb,
            &mut f_macro[0],
            &mut f_h[..nv],
            &mut f_b[..nv],
        )?;
        super::boundary_1d::apply_endpoint_flux(
            self.gas,
            &self.grid,
            self.dx,
            false,
            self.config.right_bc,
            n - 1,
            dt,
            &self.h,
            &self.b,
            sh,
            sb,
            &mut f_macro[n],
            &mut f_h[n * nv..(n + 1) * nv],
            &mut f_b[n * nv..(n + 1) * nv],
        )?;
        Ok(())
    }

    fn update_cells(
        &mut self,
        dt: f64,
        old_prims: &[Primitive1D],
        old_taus: &[f64],
        f_macro: &[Macro1D],
        f_h: &[f64],
        f_b: &[f64],
    ) -> Result<(), CfdError> {
        let n = self.config.cells;
        let nv = self.grid.velocities.len();
        for i in 0..n {
            for c in 0..3 {
                self.macros[i][c] += (f_macro[i][c] - f_macro[i + 1][c]) / self.dx;
            }
            let prim_old = old_prims[i];
            let prim_new = self.gas.primitive(self.macros[i], i)?;
            let tau_old = old_taus[i];
            let tau_new = self.gas.relaxation_time(prim_new);
            let q_old = self.heat_flux[i];

            let mut h_star = vec![0.0; nv];
            let mut b_star = vec![0.0; nv];
            let coef_new = 0.5 * dt / tau_new;
            let coef_old = 0.5 * dt / tau_old;
            let denom = 1.0 + coef_new;

            for k in 0..nv {
                let uk = self.grid.velocities[k];
                let (h_eq_old, b_eq_old) = shakhov_hb(prim_old, self.gas, q_old, uk);
                let (g_new, gb_new) = maxwellian_hb(prim_new, self.gas, uk);
                let idx = i * nv + k;
                let flux_h = (f_h[i * nv + k] - f_h[(i + 1) * nv + k]) / self.dx;
                let flux_b = (f_b[i * nv + k] - f_b[(i + 1) * nv + k]) / self.dx;
                h_star[k] =
                    (self.h[idx] + flux_h + coef_old * (h_eq_old - self.h[idx]) + coef_new * g_new)
                        / denom;
                b_star[k] = (self.b[idx]
                    + flux_b
                    + coef_old * (b_eq_old - self.b[idx])
                    + coef_new * gb_new)
                    / denom;
            }
            let q_star = self.compute_heat_flux(&h_star, &b_star, prim_new.velocity);
            let q_new = q_star / (1.0 + self.gas.prandtl * coef_new / denom);
            self.heat_flux[i] = q_new;

            for k in 0..nv {
                let uk = self.grid.velocities[k];
                let (g_new, gb_new) = maxwellian_hb(prim_new, self.gas, uk);
                let (hs_new, bs_new) = shakhov_hb(prim_new, self.gas, q_new, uk);
                let idx = i * nv + k;
                self.h[idx] = h_star[k] + (coef_new / denom) * (hs_new - g_new);
                self.b[idx] = b_star[k] + (coef_new / denom) * (bs_new - gb_new);
            }
        }
        Ok(())
    }

    fn compute_heat_flux(&self, h: &[f64], b: &[f64], u: f64) -> f64 {
        let mut q = 0.0;
        for (k, &uk) in self.grid.velocities.iter().enumerate() {
            let c = uk - u;
            q += 0.5 * self.grid.weights[k] * c * (c * c * h[k] + b[k]);
        }
        q
    }
}
