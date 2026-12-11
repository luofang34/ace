use super::quadrature::VelocityGrid;
use super::shakhov::{KineticGas, Macro1D, Primitive1D, maxwellian_hb};
use super::solver_1d::Boundary1D;
use crate::CfdError;

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_endpoint_flux(
    gas: KineticGas,
    grid: &VelocityGrid,
    dx: f64,
    is_left: bool,
    bc: Boundary1D,
    cell: usize,
    dt: f64,
    h: &[f64],
    b: &[f64],
    sh: &[f64],
    sb: &[f64],
    fm_out: &mut Macro1D,
    fh_out: &mut [f64],
    fb_out: &mut [f64],
) -> Result<(), CfdError> {
    let nv = grid.velocities.len();
    let dir = if is_left { 1.0 } else { -1.0 };
    match bc {
        Boundary1D::Outflow => {
            let mut fm = [0.0; 3];
            for k in 0..nv {
                let uk = grid.velocities[k];
                let wk = grid.weights[k];
                let hk = h[cell * nv + k];
                let bk = b[cell * nv + k];
                fh_out[k] = dt * uk * hk;
                fb_out[k] = dt * uk * bk;
                fm[0] += wk * dt * uk * hk;
                fm[1] += wk * dt * uk * uk * hk;
                fm[2] += 0.5 * wk * dt * uk * (uk * uk * hk + bk);
            }
            *fm_out = fm;
        }
        Boundary1D::IsothermalWall {
            temperature_k,
            velocity_m_s,
        } => {
            let wall_prim = Primitive1D {
                density: 1.0,
                velocity: velocity_m_s,
                pressure: gas.gas_constant * temperature_k,
            };
            let mut m_in = 0.0;
            let mut m_out_unit = 0.0;
            let half_dx = if is_left { -0.5 * dx } else { 0.5 * dx };
            let mut h_in = vec![0.0; nv];
            let mut b_in = vec![0.0; nv];
            for k in 0..nv {
                let uk = grid.velocities[k];
                let wk = grid.weights[k];
                let rel = uk * dir;
                if rel < 0.0 {
                    let hk = (h[cell * nv + k] + half_dx * sh[cell * nv + k]).max(0.0);
                    let bk = (b[cell * nv + k] + half_dx * sb[cell * nv + k]).max(0.0);
                    h_in[k] = hk;
                    b_in[k] = bk;
                    m_in += wk * (-rel) * hk;
                } else if rel > 0.0 {
                    let (gh, _) = maxwellian_hb(wall_prim, gas, uk);
                    m_out_unit += wk * rel * gh;
                }
            }
            let rho_w = if m_out_unit > 1.0e-30 {
                m_in / m_out_unit
            } else {
                0.0
            };
            let mut fm = [0.0; 3];
            for k in 0..nv {
                let uk = grid.velocities[k];
                let wk = grid.weights[k];
                let (hk, bk) = if uk * dir >= 0.0 {
                    let (gh, gb) = maxwellian_hb(wall_prim, gas, uk);
                    (rho_w * gh, rho_w * gb)
                } else {
                    (h_in[k], b_in[k])
                };
                fh_out[k] = dt * uk * hk;
                fb_out[k] = dt * uk * bk;
                fm[0] += wk * dt * uk * hk;
                fm[1] += wk * dt * uk * uk * hk;
                fm[2] += 0.5 * wk * dt * uk * (uk * uk * hk + bk);
            }
            fm[0] = 0.0;
            *fm_out = fm;
        }
        Boundary1D::Periodic => {}
    }
    Ok(())
}
