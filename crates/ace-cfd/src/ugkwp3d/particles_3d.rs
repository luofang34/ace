use rayon::prelude::*;

use super::mesh::{FaceBoundary3D, UnstructuredMesh3D};
use super::octree::BodySdf3D;
use super::thermo::{Conserved3D, PlanetaryGas};

mod sampling;
pub(crate) use sampling::{next_normal, next_unit, sample_wave_particles_3d};

const MAX_TOTAL_PARTICLES_PER_CELL: usize = 768;

/// Discrete 3D kinetic particle carrying continuous position, velocity, mass, and internal modes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Particle3D {
    pub x: [f64; 3],
    pub v: [f64; 3],
    pub mass: f64,
    pub e_rot: f64,
    pub e_vib: f64,
    pub cell: usize,
    pub newly_sampled: bool,
    pub rng: u64,
}

impl Particle3D {
    pub(crate) fn conservative(self) -> Conserved3D {
        let v2 = self.v[0] * self.v[0] + self.v[1] * self.v[1] + self.v[2] * self.v[2];
        [
            self.mass,
            self.mass * self.v[0],
            self.mass * self.v[1],
            self.mass * self.v[2],
            self.mass * (0.5 * v2 + self.e_rot + self.e_vib),
            self.mass * self.e_vib,
        ]
    }
}

struct SteppedParticle {
    particle: Particle3D,
    survived: bool,
    impulse: [f64; 3],
    heat: f64,
}

/// Streams all particles over `dt` with exact 3D AABB face traversal, wall/periodic/symmetry BCs,
/// and immersed SDF reflection, accumulating `post_particle_cell` & wall heating/force impulses.
pub(crate) fn stream_particles_3d(
    mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    dt: f64,
    taus: &[f64],
    body: Option<(&dyn BodySdf3D, f64)>,
    particles: Vec<Particle3D>,
) -> (Vec<Conserved3D>, Vec<Particle3D>, [f64; 3], f64) {
    let r = gas.gas_constant();
    let k_rot = gas.rotational_dof();
    let stepped: Vec<Option<SteppedParticle>> = particles
        .into_par_iter()
        .map(|mut p| {
            let mut impulse = [0.0_f64; 3];
            let mut heat = 0.0_f64;
            let tf = if p.newly_sampled {
                p.newly_sampled = false;
                dt
            } else {
                let tau = taus[p.cell].max(1.0e-30);
                let u = next_unit(&mut p.rng).max(1.0e-15);
                (-tau * u.ln()).min(dt)
            };
            let survived = tf >= dt - 1.0e-15;
            let mut rem_t = tf;

            for _ in 0..16 {
                if rem_t <= 1.0e-15 {
                    break;
                }
                let Some((t_exit, hit_fid, n_out)) =
                    next_convex_exit(mesh, p.cell, p.x, p.v, rem_t)
                else {
                    let next_x = [
                        p.x[0] + p.v[0] * rem_t,
                        p.x[1] + p.v[1] * rem_t,
                        p.x[2] + p.v[2] * rem_t,
                    ];
                    if let Some((sdf, time_s)) = body
                        && sdf.signed_distance(next_x, time_s) <= 0.0
                    {
                        let n = sdf.surface_normal(next_x, time_s);
                        let bc = sdf.wall_boundary(time_s, next_x);
                        let old_c = p.conservative();
                        reflect_particle_bc(&mut p, n, bc, r, k_rot, gas);
                        let new_c = p.conservative();
                        for d in 0..3 {
                            impulse[d] += old_c[d + 1] - new_c[d + 1];
                        }
                        heat += old_c[4] - new_c[4];
                        let push = 1.0e-6 * mesh.cell_size(p.cell);
                        p.x = [
                            next_x[0] + push * n[0],
                            next_x[1] + push * n[1],
                            next_x[2] + push * n[2],
                        ];
                    } else {
                        p.x = next_x;
                    }
                    break;
                };

                let next_x = [
                    p.x[0] + p.v[0] * t_exit,
                    p.x[1] + p.v[1] * t_exit,
                    p.x[2] + p.v[2] * t_exit,
                ];
                if let Some((sdf, time_s)) = body
                    && sdf.signed_distance(next_x, time_s) <= 0.0
                {
                    let n = sdf.surface_normal(next_x, time_s);
                    let bc = sdf.wall_boundary(time_s, next_x);
                    let old_c = p.conservative();
                    reflect_particle_bc(&mut p, n, bc, r, k_rot, gas);
                    let new_c = p.conservative();
                    for d in 0..3 {
                        impulse[d] += old_c[d + 1] - new_c[d + 1];
                    }
                    heat += old_c[4] - new_c[4];
                    let push = 1.0e-6 * mesh.cell_size(p.cell);
                    p.x = [
                        next_x[0] + push * n[0],
                        next_x[1] + push * n[1],
                        next_x[2] + push * n[2],
                    ];
                    if let Some(nc) = mesh.locate_cell(p.x, p.cell)
                        && !mesh.cell_is_solid[nc]
                    {
                        p.cell = nc;
                    }
                    rem_t -= t_exit;
                    continue;
                }

                p.x = next_x;
                rem_t -= t_exit;
                let probe = [
                    p.x[0] + n_out[0] * 1.0e-9,
                    p.x[1] + n_out[1] * 1.0e-9,
                    p.x[2] + n_out[2] * 1.0e-9,
                ];
                match mesh.face_boundary[hit_fid] {
                    FaceBoundary3D::Interior => {
                        let nb = if mesh.face_owner[hit_fid] == p.cell {
                            mesh.face_neighbor[hit_fid]?
                        } else {
                            mesh.face_owner[hit_fid]
                        };
                        if mesh.cell_is_solid[nb] {
                            let inward = [-n_out[0], -n_out[1], -n_out[2]];
                            let bc = body.map_or(
                                FaceBoundary3D::AdiabaticWall {
                                    velocity: [0.0; 3],
                                    accommodation: 1.0,
                                },
                                |(sdf, ts)| sdf.wall_boundary(ts, p.x),
                            );
                            let old_c = p.conservative();
                            reflect_particle_bc(&mut p, inward, bc, r, k_rot, gas);
                            let new_c = p.conservative();
                            for d in 0..3 {
                                impulse[d] += old_c[d + 1] - new_c[d + 1];
                            }
                            heat += old_c[4] - new_c[4];
                            for d in 0..3 {
                                p.x[d] += inward[d] * 1.0e-9;
                            }
                        } else if mesh.contains_point(nb, probe) {
                            p.x = probe;
                            p.cell = nb;
                        } else {
                            let nc = mesh.locate_cell(probe, nb)?;
                            p.x = probe;
                            p.cell = nc;
                        }
                    }
                    FaceBoundary3D::Outflow | FaceBoundary3D::Farfield => return None,
                    FaceBoundary3D::Symmetry => {
                        let vn = p.v[0] * n_out[0] + p.v[1] * n_out[1] + p.v[2] * n_out[2];
                        for d in 0..3 {
                            p.v[d] -= 2.0 * vn * n_out[d];
                            p.x[d] -= n_out[d] * 1.0e-9;
                        }
                    }
                    FaceBoundary3D::Periodic { shift, .. } => {
                        for d in 0..3 {
                            p.x[d] += shift[d] + n_out[d] * 1.0e-9;
                        }
                        p.cell = mesh.locate_cell(p.x, p.cell)?;
                    }
                    bc if bc.is_wall() => {
                        let inward = [-n_out[0], -n_out[1], -n_out[2]];
                        let old_c = p.conservative();
                        reflect_particle_bc(&mut p, inward, bc, r, k_rot, gas);
                        let new_c = p.conservative();
                        for d in 0..3 {
                            impulse[d] += old_c[d + 1] - new_c[d + 1];
                        }
                        heat += old_c[4] - new_c[4];
                        for d in 0..3 {
                            p.x[d] += inward[d] * 1.0e-9;
                        }
                    }
                    _ => {}
                }
            }
            Some(SteppedParticle {
                particle: p,
                survived,
                impulse,
                heat,
            })
        })
        .collect();

    let n = mesh.num_cells();
    let mut post_cell = vec![[0.0_f64; 6]; n];
    let mut survivors = Vec::with_capacity(stepped.len());
    let mut total_impulse = [0.0_f64; 3];
    let mut total_heat = 0.0_f64;
    let mut per_cell_counts = vec![0usize; n];

    for item in stepped.into_iter().flatten() {
        let SteppedParticle {
            particle: p,
            survived,
            impulse: imp,
            heat: q,
        } = item;
        for d in 0..3 {
            total_impulse[d] += imp[d];
        }
        total_heat += q;
        let pc = p.conservative();
        for c in 0..6 {
            post_cell[p.cell][c] += pc[c];
        }
        if survived && per_cell_counts[p.cell] < MAX_TOTAL_PARTICLES_PER_CELL {
            per_cell_counts[p.cell] = per_cell_counts[p.cell].wrapping_add(1);
            survivors.push(p);
        }
    }
    (post_cell, survivors, total_impulse, total_heat)
}

fn next_convex_exit(
    mesh: &UnstructuredMesh3D,
    cell: usize,
    x: [f64; 3],
    v: [f64; 3],
    rem_t: f64,
) -> Option<(f64, usize, [f64; 3])> {
    let mut best_t = rem_t;
    let mut best_hit = None;
    for &fid in mesh.cell_faces(cell) {
        let sign = if mesh.face_owner[fid] == cell {
            1.0
        } else {
            -1.0
        };
        let fn_raw = mesh.face_normals[fid];
        let n_out = [sign * fn_raw[0], sign * fn_raw[1], sign * fn_raw[2]];
        let vn = v[0] * n_out[0] + v[1] * n_out[1] + v[2] * n_out[2];
        if vn > 1.0e-18 {
            let fc = mesh.face_centers[fid];
            let dist =
                ((fc[0] - x[0]) * n_out[0] + (fc[1] - x[1]) * n_out[1] + (fc[2] - x[2]) * n_out[2])
                    .max(0.0);
            let t = dist / vn;
            if t < best_t {
                best_t = t;
                best_hit = Some((t, fid, n_out));
            }
        }
    }
    best_hit
}

fn reflect_particle_bc(
    p: &mut Particle3D,
    inward: [f64; 3],
    bc: FaceBoundary3D,
    r: f64,
    k_rot: f64,
    gas: PlanetaryGas,
) {
    let (wall_vel, temp_k, acc) = match bc {
        FaceBoundary3D::IsothermalWall {
            temperature_k,
            velocity,
            accommodation,
        } => (velocity, Some(temperature_k), accommodation),
        FaceBoundary3D::AdiabaticWall {
            velocity,
            accommodation,
        } => (velocity, None, accommodation),
        FaceBoundary3D::RadiativeWall {
            ambient_temp_k,
            accommodation,
            ..
        } => ([0.0; 3], Some(ambient_temp_k.max(300.0)), accommodation),
        _ => ([0.0; 3], None, 0.0),
    };

    let v_rel = [
        p.v[0] - wall_vel[0],
        p.v[1] - wall_vel[1],
        p.v[2] - wall_vel[2],
    ];
    let vn = v_rel[0] * inward[0] + v_rel[1] * inward[1] + v_rel[2] * inward[2];
    if next_unit(&mut p.rng) > acc.clamp(0.0, 1.0) || temp_k.is_none() {
        // Specular reflection relative to wall velocity
        p.v = [
            wall_vel[0] + v_rel[0] - 2.0 * vn * inward[0],
            wall_vel[1] + v_rel[1] - 2.0 * vn * inward[1],
            wall_vel[2] + v_rel[2] - 2.0 * vn * inward[2],
        ];
        return;
    }
    let tw = temp_k.unwrap_or(300.0);
    let seed = if inward[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let t1r = [
        inward[1] * seed[2] - inward[2] * seed[1],
        inward[2] * seed[0] - inward[0] * seed[2],
        inward[0] * seed[1] - inward[1] * seed[0],
    ];
    let m1 = (t1r[0] * t1r[0] + t1r[1] * t1r[1] + t1r[2] * t1r[2])
        .sqrt()
        .max(1.0e-30);
    let t1 = [t1r[0] / m1, t1r[1] / m1, t1r[2] / m1];
    let t2 = [
        inward[1] * t1[2] - inward[2] * t1[1],
        inward[2] * t1[0] - inward[0] * t1[2],
        inward[0] * t1[1] - inward[1] * t1[0],
    ];
    let u_n = (-2.0 * r * tw * next_unit(&mut p.rng).max(1.0e-15).ln()).sqrt();
    let sigma = (r * tw).sqrt();
    let u_t1 = sigma * next_normal(&mut p.rng);
    let u_t2 = sigma * next_normal(&mut p.rng);
    p.v = [
        wall_vel[0] + u_n * inward[0] + u_t1 * t1[0] + u_t2 * t2[0],
        wall_vel[1] + u_n * inward[1] + u_t1 * t1[1] + u_t2 * t2[1],
        wall_vel[2] + u_n * inward[2] + u_t1 * t1[2] + u_t2 * t2[2],
    ];
    p.e_rot = 0.5 * k_rot * r * tw;
    p.e_vib = if gas.two_temperature {
        gas.vibrational_energy_eq(tw)
    } else {
        0.0
    };
}
