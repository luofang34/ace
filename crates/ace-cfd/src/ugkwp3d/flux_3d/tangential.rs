use super::super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};
use crate::ugks::shakhov::moments_full;

/// Projects averaged left/right 3D WLSQ gradients onto local orthogonal tangent axes `(t1, t2)`.
pub(crate) fn project_tangential_gradients(
    grad_l: &[[f64; 3]; 6],
    grad_r: &[[f64; 3]; 6],
    t1: [f64; 3],
    t2: [f64; 3],
) -> (Conserved3D, Conserved3D) {
    let dw_t1 = std::array::from_fn(|k| {
        let g = [
            0.5 * (grad_l[k][0] + grad_r[k][0]),
            0.5 * (grad_l[k][1] + grad_r[k][1]),
            0.5 * (grad_l[k][2] + grad_r[k][2]),
        ];
        g[0] * t1[0] + g[1] * t1[1] + g[2] * t1[2]
    });
    let dw_t2 = std::array::from_fn(|k| {
        let g = [
            0.5 * (grad_l[k][0] + grad_r[k][0]),
            0.5 * (grad_l[k][1] + grad_r[k][1]),
            0.5 * (grad_l[k][2] + grad_r[k][2]),
        ];
        g[0] * t2[0] + g[1] * t2[1] + g[2] * t2[2]
    });
    (dw_t1, dw_t2)
}

/// Evaluates exact 3D transverse Gaussian moment contractions
/// $\rho_0 \langle u^{p_u} v^{p_v} w^{p_w} \cdot a \cdot \psi \rangle_{\text{full}}$.
/// Pass `(pu, 1, 0)` for `v * a` (`t1` derivative) or `(pu, 0, 1)` for `w * a` (`t2` derivative).
#[allow(clippy::too_many_arguments)]
pub(crate) fn contract_a_transverse(
    p: Primitive3D,
    lam: f64,
    k_rot: f64,
    a: [f64; 5],
    m: [f64; 7],
    pu: usize,
    pv: usize,
    pw: usize,
    gas: PlanetaryGas,
) -> Conserved3D {
    let rho = p.density;
    let vm = moments_full(p.velocity[1], lam);
    let wm = moments_full(p.velocity[2], lam);

    let f_m0 = rho * moment_with_a(&m, &vm, &wm, k_rot, lam, a, pu, pv, pw, 0);
    let f_mu = rho * moment_with_a(&m, &vm, &wm, k_rot, lam, a, pu + 1, pv, pw, 0);
    let f_mv = rho * moment_with_a(&m, &vm, &wm, k_rot, lam, a, pu, pv + 1, pw, 0);
    let f_mw = rho * moment_with_a(&m, &vm, &wm, k_rot, lam, a, pu, pv, pw + 1, 0);
    let f_me_tr = 0.5
        * rho
        * (moment_with_a(&m, &vm, &wm, k_rot, lam, a, pu + 2, pv, pw, 0)
            + moment_with_a(&m, &vm, &wm, k_rot, lam, a, pu, pv + 2, pw, 0)
            + moment_with_a(&m, &vm, &wm, k_rot, lam, a, pu, pv, pw + 2, 0)
            + moment_with_a(&m, &vm, &wm, k_rot, lam, a, pu, pv, pw, 2));
    let e_v = if gas.two_temperature {
        gas.vibrational_energy_eq(p.temperature_v)
    } else {
        0.0
    };
    let f_mvib = e_v * f_m0;
    [f_m0, f_mu, f_mv, f_mw, f_me_tr + f_mvib, f_mvib]
}

#[allow(clippy::too_many_arguments)]
fn moment_with_a(
    m: &[f64; 7],
    vm: &[f64; 7],
    wm: &[f64; 7],
    k_rot: f64,
    lam: f64,
    a: [f64; 5],
    pu: usize,
    pv: usize,
    pw: usize,
    px: usize,
) -> f64 {
    let xi = |d: usize| match d {
        0 => 1.0,
        2 => 0.5 * k_rot / lam,
        _ => 0.25 * k_rot * (k_rot + 2.0) / (lam * lam),
    };
    let t0 = a[0] * m[pu] * vm[pv] * wm[pw] * xi(px);
    let t1 = a[1] * m[pu + 1] * vm[pv] * wm[pw] * xi(px);
    let t2 = a[2] * m[pu] * vm[pv + 1] * wm[pw] * xi(px);
    let t3 = a[3] * m[pu] * vm[pv] * wm[pw + 1] * xi(px);
    let t4 = 0.5
        * a[4]
        * (m[pu + 2] * vm[pv] * wm[pw] * xi(px)
            + m[pu] * vm[pv + 2] * wm[pw] * xi(px)
            + m[pu] * vm[pv] * wm[pw + 2] * xi(px)
            + m[pu] * vm[pv] * wm[pw] * xi(px + 2));
    t0 + t1 + t2 + t3 + t4
}
