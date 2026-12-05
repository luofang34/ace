use rayon::prelude::*;

use super::mesh::{FaceBoundary3D, UnstructuredMesh3D};
use super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};

/// Smooth spatial gradients `[dW/dx, dW/dy, dW/dz]` per conservative variable and shock-sensor scaling.
#[derive(Debug, Clone)]
pub(crate) struct Reconstruction3D {
    pub gradients: Vec<[[f64; 3]; 6]>,
    pub limiters: Vec<[f64; 6]>,
    pub shock_sensor: Vec<f64>,
}

/// Computes parallel weighted least-squares (WLSQ) gradients, Venkatakrishnan limiters,
/// and pressure-Mach continuous shock sensors across all mesh cells.
pub(crate) fn compute_reconstruction(
    mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    macros: &[Conserved3D],
    prims: &[Primitive3D],
    freestream: Primitive3D,
    first_order_only: bool,
) -> Reconstruction3D {
    let n = mesh.num_cells();
    if first_order_only {
        return Reconstruction3D {
            gradients: vec![[[0.0; 3]; 6]; n],
            limiters: vec![[0.0; 6]; n],
            shock_sensor: vec![0.0; n],
        };
    }

    let results: Vec<([[f64; 3]; 6], [f64; 6], f64)> = (0..n)
        .into_par_iter()
        .map(|c| {
            if mesh.cell_is_solid[c] {
                return ([[0.0; 3]; 6], [0.0; 6], 0.0);
            }
            let grad = cell_wlsq_gradient(mesh, macros, c);
            let lim = cell_venkatakrishnan(mesh, macros, c, &grad);
            let sensor = cell_shock_sensor(mesh, gas, prims, freestream, c);
            (grad, lim, sensor)
        })
        .collect();

    let mut gradients = Vec::with_capacity(n);
    let mut limiters = Vec::with_capacity(n);
    let mut shock_seed = Vec::with_capacity(n);
    for (g, l, s) in results {
        gradients.push(g);
        limiters.push(l);
        shock_seed.push(s);
    }
    let mut shock_sensor = shock_seed.clone();
    // Propagate shock indicator across 1-ring neighbors so post-shock transverse faces
    // suppress blunt-body carbuncle oscillations without affecting smooth boundary layers.
    for fid in 0..mesh.num_faces() {
        let o = mesh.face_owner[fid];
        if let Some(nb) = mesh.face_neighbor[fid] {
            shock_sensor[o] = shock_sensor[o].max(shock_seed[nb]);
            shock_sensor[nb] = shock_sensor[nb].max(shock_seed[o]);
        }
    }
    Reconstruction3D {
        gradients,
        limiters,
        shock_sensor,
    }
}

fn cell_wlsq_gradient(
    mesh: &UnstructuredMesh3D,
    macros: &[Conserved3D],
    c: usize,
) -> [[f64; 3]; 6] {
    let xc = mesh.cell_centers[c];
    let mut ata = [[0.0_f64; 3]; 3];
    let mut rhs = [[0.0_f64; 3]; 6];
    let mut count = 0usize;

    for &fid in mesh.cell_faces(c) {
        let nb = if mesh.face_owner[fid] == c {
            mesh.face_neighbor[fid]
        } else {
            Some(mesh.face_owner[fid])
        };
        let Some(nb_id) = nb else {
            continue;
        };
        let xn = mesh.cell_centers[nb_id];
        let d = [xn[0] - xc[0], xn[1] - xc[1], xn[2] - xc[2]];
        let dist_sq = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).max(1.0e-24);
        let w = 1.0 / dist_sq;
        for row in 0..3 {
            for col in 0..3 {
                ata[row][col] += w * d[row] * d[col];
            }
            for var in 0..6 {
                rhs[var][row] += w * d[row] * (macros[nb_id][var] - macros[c][var]);
            }
        }
        count = count.wrapping_add(1);
    }

    if count == 0 {
        return [[0.0; 3]; 6];
    }
    let scale = (ata[0][0] + ata[1][1] + ata[2][2]).max(1.0e-24);
    let ridge = 1.0e-8 * scale;
    for axis in 0..3 {
        if ata[axis][axis] <= ridge {
            ata[axis][axis] = 1.0;
            for row_rhs in &mut rhs {
                row_rhs[axis] = 0.0;
            }
            for other in 0..3 {
                if other != axis {
                    ata[axis][other] = 0.0;
                    ata[other][axis] = 0.0;
                }
            }
        }
    }

    let mut out = [[0.0_f64; 3]; 6];
    for var in 0..6 {
        out[var] = solve_3x3(ata, rhs[var]).unwrap_or([0.0; 3]);
    }
    out
}

fn cell_venkatakrishnan(
    mesh: &UnstructuredMesh3D,
    macros: &[Conserved3D],
    c: usize,
    grad: &[[f64; 3]; 6],
) -> [f64; 6] {
    let h = mesh.cell_size(c);
    let k_param = 2.0_f64;
    let eps_base = (k_param * h).powi(3);
    let mut lim = [1.0_f64; 6];
    for var in 0..6 {
        let wc = macros[c][var];
        let mut w_min = wc;
        let mut w_max = wc;
        for &fid in mesh.cell_faces(c) {
            let nb = if mesh.face_owner[fid] == c {
                mesh.face_neighbor[fid]
            } else {
                Some(mesh.face_owner[fid])
            };
            if let Some(nb_id) = nb {
                w_min = w_min.min(macros[nb_id][var]);
                w_max = w_max.max(macros[nb_id][var]);
            }
        }
        let scale = wc.abs().max(1.0);
        let eps2 = eps_base * scale * scale;
        let mut phi = 1.0_f64;
        let xc = mesh.cell_centers[c];
        for &fid in mesh.cell_faces(c) {
            if !matches!(mesh.face_boundary[fid], FaceBoundary3D::Interior) {
                continue;
            }
            let xf = mesh.face_centers[fid];
            let delta = grad[var][0] * (xf[0] - xc[0])
                + grad[var][1] * (xf[1] - xc[1])
                + grad[var][2] * (xf[2] - xc[2]);
            let d_lim = if delta > 1.0e-18 {
                let du = w_max - wc;
                ((du * du + eps2) * delta + 2.0 * delta * delta * du)
                    / (du * du + 2.0 * delta * delta + du * delta + eps2)
                    / delta
            } else if delta < -1.0e-18 {
                let dl = w_min - wc;
                ((dl * dl + eps2) * delta + 2.0 * delta * delta * dl)
                    / (dl * dl + 2.0 * delta * delta + dl * delta + eps2)
                    / delta
            } else {
                1.0
            };
            phi = phi.min(d_lim.clamp(0.0, 1.0));
        }
        lim[var] = phi;
    }
    lim
}

/// Evaluates `cell` state extrapolated to `face_center`, enforcing Zhang-Shu positivity.
pub(crate) fn evaluate_face_state(
    gas: PlanetaryGas,
    cell: usize,
    cell_center: [f64; 3],
    face_center: [f64; 3],
    w_cell: Conserved3D,
    rec: &Reconstruction3D,
) -> Conserved3D {
    let sensor = rec.shock_sensor[cell];
    let damp = 1.0 - sensor;
    let dx = face_center[0] - cell_center[0];
    let dy = face_center[1] - cell_center[1];
    let dz = face_center[2] - cell_center[2];
    let candidate: Conserved3D = std::array::from_fn(|v| {
        let dg = rec.gradients[cell][v][0] * dx
            + rec.gradients[cell][v][1] * dy
            + rec.gradients[cell][v][2] * dz;
        w_cell[v] + damp * rec.limiters[cell][v] * dg
    });
    if gas.primitive(candidate, cell).is_ok() {
        candidate
    } else {
        w_cell
    }
}

fn cell_shock_sensor(
    mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    prims: &[Primitive3D],
    _freestream: Primitive3D,
    c: usize,
) -> f64 {
    let p = prims[c];
    let _ = gas;
    let mut max_dp = 0.0_f64;
    for &fid in mesh.cell_faces(c) {
        let nb = if mesh.face_owner[fid] == c {
            mesh.face_neighbor[fid]
        } else {
            Some(mesh.face_owner[fid])
        };
        if let Some(nb_id) = nb {
            let dp = (prims[nb_id].pressure - p.pressure).abs()
                / (prims[nb_id].pressure + p.pressure).max(1.0e-30);
            max_dp = max_dp.max(dp);
        }
    }
    ((max_dp - 0.15) / 0.25).clamp(0.0, 1.0)
}

fn solve_3x3(a: [[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if !det.is_finite() || det.abs() <= 1.0e-30 {
        return None;
    }
    let inv_det = 1.0 / det;
    let x0 = (b[0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (b[1] * a[2][2] - a[1][2] * b[2])
        + a[0][2] * (b[1] * a[2][1] - a[1][1] * b[2]))
        * inv_det;
    let x1 = (a[0][0] * (b[1] * a[2][2] - a[1][2] * b[2])
        - b[0] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * b[2] - b[1] * a[2][0]))
        * inv_det;
    let x2 = (a[0][0] * (a[1][1] * b[2] - b[1] * a[2][1])
        - a[0][1] * (a[1][0] * b[2] - b[1] * a[2][0])
        + b[0] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]))
        * inv_det;
    Some([x0, x1, x2])
}
