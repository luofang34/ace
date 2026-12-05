use core::f64::consts::TAU;
use rayon::prelude::*;

use super::super::mesh::UnstructuredMesh3D;
use super::super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};
use super::Particle3D;
use crate::CfdError;

const MAX_NEW_PARTICLES_PER_CELL: usize = 512;

pub(crate) fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

pub(crate) fn next_unit(state: &mut u64) -> f64 {
    *state = splitmix64(*state);
    ((*state >> 11) as f64) / ((1_u64 << 53) as f64)
}

pub(crate) fn next_normal(state: &mut u64) -> f64 {
    let u1 = next_unit(state).max(1.0e-15);
    let u2 = next_unit(state);
    (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
}

/// Samples adaptive free-transport particles from the wave component and builds `wave_rem`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sample_wave_particles_3d(
    mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    dt: f64,
    m_ref: f64,
    seed: u64,
    step: usize,
    wave: &[Conserved3D],
    prims: &[Primitive3D],
    taus: &[f64],
    particles: &mut Vec<Particle3D>,
    pre_particle_cell: &mut [Conserved3D],
) -> Result<Vec<Conserved3D>, CfdError> {
    let n = mesh.num_cells();
    let per_cell: Vec<(Conserved3D, Vec<Particle3D>, Conserved3D)> = (0..n)
        .into_par_iter()
        .map(|i| {
            if mesh.cell_is_solid[i] {
                return ([0.0; 6], Vec::new(), [0.0; 6]);
            }
            let vol = mesh.cell_volumes[i];
            let alpha = (-dt / taus[i].max(1.0e-30)).exp();
            let rho_h = wave[i][0].max(0.0);
            let m_plus = alpha * rho_h * vol;
            let raw_count = (m_plus / m_ref).floor() as usize;
            let mt4 = if dt / taus[i].max(1.0e-30) < 1.0e-4 {
                dt * (1.0 - 0.5 * dt / taus[i].max(1.0e-30))
            } else {
                taus[i].max(1.0e-30) * (1.0 - alpha)
            };

            if raw_count == 0 || alpha <= 1.0e-12 || rho_h <= 1.0e-18 {
                let rem = if wave[i][0] > 1.0e-18 && gas.primitive(wave[i], i).is_ok() {
                    wave[i]
                } else {
                    let scale = (rho_h.max(1.0e-18)) / prims[i].density;
                    gas.conservative(Primitive3D {
                        density: rho_h.max(1.0e-18),
                        pressure: scale * prims[i].pressure,
                        ..prims[i]
                    })
                };
                return (rem, Vec::new(), [0.0; 6]);
            }

            let count = raw_count.min(MAX_NEW_PARTICLES_PER_CELL);
            let rem_frac = if mt4 > 1.0e-30 {
                ((mt4 - dt * alpha) / mt4).clamp(0.0, 1.0)
            } else {
                1.0 - alpha
            };
            let rem_rho = (rem_frac * rho_h).max(1.0e-18);
            let wave_rem_i = gas.conservative(Primitive3D {
                density: rem_rho,
                pressure: (rem_rho / prims[i].density) * prims[i].pressure,
                ..prims[i]
            });

            let sampled_rho = alpha * rho_h;
            let sampled_prim = Primitive3D {
                density: sampled_rho,
                pressure: (sampled_rho / prims[i].density) * prims[i].pressure,
                ..prims[i]
            };
            let sampled_w = gas.conservative(sampled_prim);
            let m_tot = sampled_w[0] * vol;
            let mp = m_tot / count as f64;
            let mut rng = splitmix64(
                seed ^ (step as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    ^ (i as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9),
            );
            let r = gas.gas_constant();
            let sigma = (r * sampled_prim.temperature_tr).sqrt();
            let mut vs = Vec::with_capacity(count);
            let mut mean_v = [0.0_f64; 3];
            for _ in 0..count {
                let v = [
                    sigma * next_normal(&mut rng),
                    sigma * next_normal(&mut rng),
                    sigma * next_normal(&mut rng),
                ];
                for d in 0..3 {
                    mean_v[d] += v[d];
                }
                vs.push(v);
            }
            for mv in &mut mean_v {
                *mv /= count as f64;
            }
            let mut sq_sum = 0.0_f64;
            for v in &mut vs {
                for d in 0..3 {
                    v[d] -= mean_v[d];
                    sq_sum += v[d] * v[d];
                }
            }
            let target_tr_ke = 1.5 * m_tot * r * sampled_prim.temperature_tr;
            let beta = if count >= 2 && sq_sum > 1.0e-30 {
                (2.0 * target_tr_ke / (mp * sq_sum)).sqrt()
            } else {
                0.0
            };
            let mut actual_ke = 0.0;
            for v in &mut vs {
                for d in 0..3 {
                    v[d] = sampled_prim.velocity[d] + beta * v[d];
                }
                actual_ke += 0.5 * mp * (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
            }
            let target_ev = sampled_w[5] * vol;
            let target_e_tot = sampled_w[4] * vol;
            let e_vib = (target_ev / m_tot).max(0.0);
            let e_rot = ((target_e_tot - target_ev - actual_ke) / m_tot).max(0.0);

            let min = mesh.cell_min_bounds[i];
            let max = mesh.cell_max_bounds[i];
            let mut spawned = Vec::with_capacity(count);
            let mut added_w = [0.0_f64; 6];
            for v in vs {
                let x = [
                    min[0] + next_unit(&mut rng) * (max[0] - min[0]),
                    min[1] + next_unit(&mut rng) * (max[1] - min[1]),
                    min[2] + next_unit(&mut rng) * (max[2] - min[2]),
                ];
                let p = Particle3D {
                    x,
                    v,
                    mass: mp,
                    e_rot,
                    e_vib,
                    cell: i,
                    newly_sampled: true,
                    rng: splitmix64(rng),
                };
                rng = splitmix64(rng);
                let pc = p.conservative();
                for c in 0..6 {
                    added_w[c] += pc[c];
                }
                spawned.push(p);
            }
            (wave_rem_i, spawned, added_w)
        })
        .collect();

    let mut wave_rem = Vec::with_capacity(n);
    for (i, (wr, spawned, added)) in per_cell.into_iter().enumerate() {
        wave_rem.push(wr);
        for c in 0..6 {
            pre_particle_cell[i][c] += added[c];
        }
        particles.extend(spawned);
    }
    Ok(wave_rem)
}
