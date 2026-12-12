use super::super::mesh::UnstructuredMesh3D;
use super::thermo::{MAX_REACTIVE_SPECIES, ReactiveConserved, ReactiveMixture, ReactivePrimitive};

pub(super) fn muscl_reconstruct(
    mesh: &UnstructuredMesh3D,
    mix: &ReactiveMixture,
    prims: &[ReactivePrimitive],
    cell: usize,
    face_center: [f64; 3],
    second_order: bool,
) -> ReactivePrimitive {
    let base = prims[cell];
    if !second_order {
        return base;
    }
    let cc = mesh.cell_centers[cell];
    let dx = [
        face_center[0] - cc[0],
        face_center[1] - cc[1],
        face_center[2] - cc[2],
    ];
    let mut grad_p = [0.0; 3];
    let mut count = 0usize;
    for &fid in mesh.cell_faces(cell) {
        if let Some(nb) = mesh.face_neighbor[fid] {
            let other = if nb == cell { mesh.face_owner[fid] } else { nb };
            let oc = mesh.cell_centers[other];
            let dc = [oc[0] - cc[0], oc[1] - cc[1], oc[2] - cc[2]];
            let d2 = (dc[0] * dc[0] + dc[1] * dc[1] + dc[2] * dc[2]).max(1.0e-18);
            let dp = prims[other].pressure - base.pressure;
            for d in 0..3 {
                grad_p[d] += dp * dc[d] / d2;
            }
            count = count.wrapping_add(1);
        }
    }
    if count == 0 {
        return base;
    }
    let scale = 1.0 / (count as f64);
    let dp_ext = 0.35 * scale * (grad_p[0] * dx[0] + grad_p[1] * dx[1] + grad_p[2] * dx[2]);
    let p_new = (base.pressure + dp_ext).clamp(0.5 * base.pressure, 1.5 * base.pressure);
    let r_mix = mix.specific_gas_constant(&base.mass_fractions);
    let t_new = (p_new / (base.density * r_mix)).clamp(150.0, 6_000.0);
    ReactivePrimitive {
        pressure: p_new,
        temperature_k: t_new,
        ..base
    }
}

pub(super) fn blend_midpoint(
    u0: &ReactiveConserved,
    u1: &ReactiveConserved,
    rhs2: &ReactiveConserved,
    dt: f64,
    num_sp: usize,
) -> ReactiveConserved {
    let mut out = ReactiveConserved {
        mass: 0.5 * (u0.mass + u1.mass + dt * rhs2.mass),
        momentum: [
            0.5 * (u0.momentum[0] + u1.momentum[0] + dt * rhs2.momentum[0]),
            0.5 * (u0.momentum[1] + u1.momentum[1] + dt * rhs2.momentum[1]),
            0.5 * (u0.momentum[2] + u1.momentum[2] + dt * rhs2.momentum[2]),
        ],
        total_energy: 0.5 * (u0.total_energy + u1.total_energy + dt * rhs2.total_energy),
        species_rho: [0.0; MAX_REACTIVE_SPECIES],
    };
    for i in 0..num_sp {
        out.species_rho[i] =
            0.5 * (u0.species_rho[i] + u1.species_rho[i] + dt * rhs2.species_rho[i]);
    }
    out
}

pub(super) fn enforce_positivity(mix: &ReactiveMixture, u: &mut ReactiveConserved) {
    u.mass = u.mass.max(1.0e-9);
    let mut sum_sp = 0.0;
    for sr in u.species_rho.iter_mut().take(mix.num_species) {
        *sr = sr.max(0.0);
        sum_sp += *sr;
    }
    if sum_sp > 1.0e-18 {
        let s = u.mass / sum_sp;
        for sr in u.species_rho.iter_mut().take(mix.num_species) {
            *sr *= s;
        }
    } else {
        u.species_rho[0] = u.mass;
    }
}
