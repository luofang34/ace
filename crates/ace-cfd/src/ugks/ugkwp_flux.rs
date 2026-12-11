use super::shakhov::{
    KineticGas, Macro1D, MultiscaleWeights, Primitive1D, micro_slope, moment_base, moment_flux_a,
    moments_full, moments_half_neg, moments_half_pos, van_leer_slope,
};
use super::solver_1d::Boundary1D;
use crate::CfdError;

pub(crate) fn compute_wave_fluxes(
    gas: KineticGas,
    dx: f64,
    dt: f64,
    bcs: (Boundary1D, Boundary1D),
    macros: &[Macro1D],
    prims: &[Primitive1D],
    wave_rem: &[Macro1D],
) -> Result<Vec<Macro1D>, CfdError> {
    let (left_bc, right_bc) = bcs;
    let n = macros.len();
    let sw = reconstruct_slopes(macros, dx);
    let sh = reconstruct_slopes(wave_rem, dx);
    let mut f_wave = vec![[0.0; 3]; n + 1];

    for (face, slot) in f_wave.iter_mut().enumerate().take(n).skip(1) {
        *slot = interior_wave_face(gas, dx, dt, face - 1, face, macros, &sw, &sh, wave_rem)?;
    }
    if matches!(
        (left_bc, right_bc),
        (Boundary1D::Periodic, Boundary1D::Periodic)
    ) {
        let fm = interior_wave_face(gas, dx, dt, n - 1, 0, macros, &sw, &sh, wave_rem)?;
        f_wave[0] = fm;
        f_wave[n] = fm;
    } else {
        f_wave[0] = endpoint_wave_flux(gas, true, left_bc, 0, dt, prims[0], wave_rem[0])?;
        f_wave[n] = endpoint_wave_flux(
            gas,
            false,
            right_bc,
            n - 1,
            dt,
            prims[n - 1],
            wave_rem[n - 1],
        )?;
    }
    Ok(f_wave)
}

#[allow(clippy::too_many_arguments)]
fn interior_wave_face(
    gas: KineticGas,
    dx: f64,
    dt: f64,
    left: usize,
    right: usize,
    macros: &[Macro1D],
    sw: &[Macro1D],
    sh: &[Macro1D],
    wave_rem: &[Macro1D],
) -> Result<Macro1D, CfdError> {
    let k_dof = gas.internal_dof();
    let wl_face = std::array::from_fn(|c| macros[left][c] + 0.5 * dx * sw[left][c]);
    let wr_face = std::array::from_fn(|c| macros[right][c] - 0.5 * dx * sw[right][c]);
    let prim_l = gas.primitive(wl_face, left)?;
    let prim_r = gas.primitive(wr_face, right)?;
    let lam_l = gas.lambda(prim_l);
    let lam_r = gas.lambda(prim_r);
    let m_pos = moments_half_pos(prim_l.velocity, lam_l);
    let m_neg = moments_half_neg(prim_r.velocity, lam_r);
    let w0_l = moment_base(prim_l.density, lam_l, k_dof, m_pos, 0);
    let w0_r = moment_base(prim_r.density, lam_r, k_dof, m_neg, 0);
    let w0 = std::array::from_fn(|c| w0_l[c] + w0_r[c]);

    let prim0 = gas.primitive(w0, left)?;
    let lam0 = gas.lambda(prim0);
    let tau0 = gas.relaxation_time(prim0);
    let mw = MultiscaleWeights::compute(dt, tau0);

    let dw_l = std::array::from_fn(|c| (w0[c] - macros[left][c]) / (0.5 * dx));
    let dw_r = std::array::from_fn(|c| (macros[right][c] - w0[c]) / (0.5 * dx));
    let a_l = micro_slope(prim0, lam0, k_dof, dw_l);
    let a_r = micro_slope(prim0, lam0, k_dof, dw_r);

    let m0_full = moments_full(prim0.velocity, lam0);
    let m0_pos = moments_half_pos(prim0.velocity, lam0);
    let m0_neg = moments_half_neg(prim0.velocity, lam0);
    let fa_l1 = moment_flux_a(prim0.density, lam0, k_dof, a_l, m0_pos, 1);
    let fa_r1 = moment_flux_a(prim0.density, lam0, k_dof, a_r, m0_neg, 1);
    let dw_dt = std::array::from_fn(|c| -(fa_l1[c] + fa_r1[c]));
    let a_t = micro_slope(prim0, lam0, k_dof, dw_dt);

    let fg0 = moment_base(prim0.density, lam0, k_dof, m0_full, 1);
    let fa_l2 = moment_flux_a(prim0.density, lam0, k_dof, a_l, m0_pos, 2);
    let fa_r2 = moment_flux_a(prim0.density, lam0, k_dof, a_r, m0_neg, 2);
    let fa_t1 = moment_flux_a(prim0.density, lam0, k_dof, a_t, m0_full, 1);

    let mut flux = std::array::from_fn(|c| {
        mw.mt1 * fg0[c] + mw.mt2 * (fa_l2[c] + fa_r2[c]) + mw.mt3 * fa_t1[c]
    });

    let wh_l = std::array::from_fn(|c| wave_rem[left][c] + 0.5 * dx * sh[left][c]);
    let wh_r = std::array::from_fn(|c| wave_rem[right][c] - 0.5 * dx * sh[right][c]);
    if wh_l[0] > 1.0e-18
        && let Ok(pl_h) = gas.primitive(wh_l, left)
    {
        let ll = gas.lambda(pl_h);
        let mp = moments_half_pos(pl_h.velocity, ll);
        let ah = micro_slope(pl_h, ll, k_dof, sh[left]);
        let f0 = moment_base(pl_h.density, ll, k_dof, mp, 1);
        let fa = moment_flux_a(pl_h.density, ll, k_dof, ah, mp, 2);
        for c in 0..3 {
            flux[c] += mw.mt4 * f0[c] + mw.mt5 * fa[c];
        }
    }
    if wh_r[0] > 1.0e-18
        && let Ok(pr_h) = gas.primitive(wh_r, right)
    {
        let lr = gas.lambda(pr_h);
        let mn = moments_half_neg(pr_h.velocity, lr);
        let ah = micro_slope(pr_h, lr, k_dof, sh[right]);
        let f0 = moment_base(pr_h.density, lr, k_dof, mn, 1);
        let fa = moment_flux_a(pr_h.density, lr, k_dof, ah, mn, 2);
        for c in 0..3 {
            flux[c] += mw.mt4 * f0[c] + mw.mt5 * fa[c];
        }
    }
    Ok(flux)
}

fn endpoint_wave_flux(
    gas: KineticGas,
    is_left: bool,
    bc: Boundary1D,
    cell: usize,
    dt: f64,
    prim: Primitive1D,
    wh: Macro1D,
) -> Result<Macro1D, CfdError> {
    let k_dof = gas.internal_dof();
    match bc {
        Boundary1D::Outflow => {
            if wh[0] <= 1.0e-18 {
                return Ok([0.0; 3]);
            }
            let p = gas.primitive(wh, cell)?;
            let lam = gas.lambda(p);
            let mf = moments_full(p.velocity, lam);
            let f0 = moment_base(p.density, lam, k_dof, mf, 1);
            Ok(std::array::from_fn(|c| dt * f0[c]))
        }
        Boundary1D::IsothermalWall {
            temperature_k,
            velocity_m_s,
        } => {
            let tau = gas.relaxation_time(prim);
            let mw = MultiscaleWeights::compute(dt, tau);
            let lam_m = gas.lambda(prim);
            let half_in_m = if is_left {
                moments_half_neg(prim.velocity, lam_m)
            } else {
                moments_half_pos(prim.velocity, lam_m)
            };
            let g_in = moment_base(prim.density, lam_m, k_dof, half_in_m, 1);
            let mut f_in: Macro1D = std::array::from_fn(|c| mw.mt1 * g_in[c]);
            if wh[0] > 1.0e-18
                && let Ok(p) = gas.primitive(wh, cell)
            {
                let lam = gas.lambda(p);
                let half_in = if is_left {
                    moments_half_neg(p.velocity, lam)
                } else {
                    moments_half_pos(p.velocity, lam)
                };
                let fh_in = moment_base(p.density, lam, k_dof, half_in, 1);
                for c in 0..3 {
                    f_in[c] += mw.mt4 * fh_in[c];
                }
            }
            let wall_prim = Primitive1D {
                density: 1.0,
                velocity: velocity_m_s,
                pressure: gas.gas_constant * temperature_k,
            };
            let lam_w = gas.lambda(wall_prim);
            let half_out = if is_left {
                moments_half_pos(wall_prim.velocity, lam_w)
            } else {
                moments_half_neg(wall_prim.velocity, lam_w)
            };
            let f_unit = moment_base(1.0, lam_w, k_dof, half_out, 1);
            let rho_w_int = if f_unit[0].abs() > 1.0e-30 {
                (-f_in[0] / f_unit[0]).max(0.0)
            } else {
                0.0
            };
            Ok([
                0.0,
                f_in[1] + rho_w_int * f_unit[1],
                f_in[2] + rho_w_int * f_unit[2],
            ])
        }
        Boundary1D::Periodic => Ok([0.0; 3]),
    }
}

fn reconstruct_slopes(fields: &[Macro1D], dx: f64) -> Vec<Macro1D> {
    let n = fields.len();
    let mut slopes = vec![[0.0; 3]; n];
    for i in 1..n.saturating_sub(1) {
        for c in 0..3 {
            let dl = (fields[i][c] - fields[i - 1][c]) / dx;
            let dr = (fields[i + 1][c] - fields[i][c]) / dx;
            slopes[i][c] = van_leer_slope(dl, dr);
        }
    }
    slopes
}
