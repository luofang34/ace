use crate::CfdError;

use super::{FaceBoundary3D, UnstructuredMesh3D};

impl UnstructuredMesh3D {
    /// Builds a 3D single-layer azimuthal wedge of a body-fitted spherical forebody centered at the origin,
    /// facing `-X` freestream flow (`+X` downstream) with exact discrete GCL conservation.
    pub fn body_fitted_sphere_wedge(
        radius_m: f64,
        outer_radius_m: f64,
        nr: usize,
        nt: usize,
        stretching: f64,
        wedge_half_angle_rad: f64,
        wall_bc: FaceBoundary3D,
    ) -> Result<Self, CfdError> {
        if nr < 2
            || nt < 2
            || radius_m <= 0.0
            || outer_radius_m <= radius_m
            || wedge_half_angle_rad <= 0.0
            || wedge_half_angle_rad >= 0.4
            || stretching < 0.0
        {
            return Err(CfdError::Configuration(
                "invalid body_fitted_sphere_wedge parameters".into(),
            ));
        }
        let n_cells = nr * nt;
        let idx = |ir: usize, it: usize| ir * nt + it;
        let v_idx = |ir: usize, it: usize, ip: usize| (ip * (nr + 1) + ir) * (nt + 1) + it;

        let mut vertices = Vec::with_capacity(2 * (nr + 1) * (nt + 1));
        for ip in 0..=1 {
            let phi = if ip == 0 {
                -wedge_half_angle_rad
            } else {
                wedge_half_angle_rad
            };
            let (sp, cp) = phi.sin_cos();
            for ir in 0..=nr {
                let s = ir as f64 / nr as f64;
                let frac = if stretching > 1.0e-6 {
                    ((stretching * s).exp() - 1.0) / (stretching.exp() - 1.0)
                } else {
                    s
                };
                let r = radius_m + (outer_radius_m - radius_m) * frac;
                for it in 0..=nt {
                    let theta = 0.5 * std::f64::consts::PI * (it as f64 / nt as f64);
                    let (st, ct) = theta.sin_cos();
                    vertices.push([-r * ct, r * st * cp, r * st * sp]);
                }
            }
        }

        let mut cell_centers = Vec::with_capacity(n_cells);
        let mut cell_volumes = Vec::with_capacity(n_cells);
        let mut cell_min_bounds = Vec::with_capacity(n_cells);
        let mut cell_max_bounds = Vec::with_capacity(n_cells);
        let mut cell_hex_vertices = Vec::with_capacity(n_cells);
        for ir in 0..nr {
            for it in 0..nt {
                let hex = [
                    v_idx(ir, it, 0),
                    v_idx(ir + 1, it, 0),
                    v_idx(ir + 1, it + 1, 0),
                    v_idx(ir, it + 1, 0),
                    v_idx(ir, it, 1),
                    v_idx(ir + 1, it, 1),
                    v_idx(ir + 1, it + 1, 1),
                    v_idx(ir, it + 1, 1),
                ];
                let (center, vol, min_b, max_b) = hex_geometry(&vertices, hex);
                cell_centers.push(center);
                cell_volumes.push(vol);
                cell_min_bounds.push(min_b);
                cell_max_bounds.push(max_b);
                cell_hex_vertices.push(hex);
            }
        }

        let mut mesh = Self {
            cell_centers,
            cell_volumes,
            cell_min_bounds,
            cell_max_bounds,
            cell_is_solid: vec![false; n_cells],
            cell_wall_distance: vec![1.0e6; n_cells],
            face_owner: Vec::new(),
            face_neighbor: Vec::new(),
            face_boundary: Vec::new(),
            face_centers: Vec::new(),
            face_normals: Vec::new(),
            face_areas: Vec::new(),
            cell_face_offsets: Vec::new(),
            cell_face_indices: Vec::new(),
            color_groups: Vec::new(),
            cell_color_rank: Vec::new(),
            ibm_ghosts: Vec::new(),
            vertices,
            cell_hex_vertices,
            octree: None,
        };

        for ir in 0..nr {
            for it in 0..nt {
                let c = idx(ir, it);
                let hex = mesh.cell_hex_vertices[c];
                let cc = mesh.cell_centers[c];
                if ir == 0 {
                    push_quad(
                        &mut mesh,
                        c,
                        None,
                        wall_bc,
                        cc,
                        [hex[0], hex[4], hex[7], hex[3]],
                    );
                }
                if ir + 1 < nr {
                    push_quad(
                        &mut mesh,
                        c,
                        Some(idx(ir + 1, it)),
                        FaceBoundary3D::Interior,
                        cc,
                        [hex[1], hex[2], hex[6], hex[5]],
                    );
                } else {
                    push_quad(
                        &mut mesh,
                        c,
                        None,
                        FaceBoundary3D::Farfield,
                        cc,
                        [hex[1], hex[2], hex[6], hex[5]],
                    );
                }
                if it + 1 < nt {
                    push_quad(
                        &mut mesh,
                        c,
                        Some(idx(ir, it + 1)),
                        FaceBoundary3D::Interior,
                        cc,
                        [hex[3], hex[7], hex[6], hex[2]],
                    );
                } else {
                    push_quad(
                        &mut mesh,
                        c,
                        None,
                        FaceBoundary3D::Outflow,
                        cc,
                        [hex[3], hex[7], hex[6], hex[2]],
                    );
                }
                push_quad(
                    &mut mesh,
                    c,
                    None,
                    FaceBoundary3D::Symmetry,
                    cc,
                    [hex[0], hex[3], hex[2], hex[1]],
                );
                push_quad(
                    &mut mesh,
                    c,
                    None,
                    FaceBoundary3D::Symmetry,
                    cc,
                    [hex[4], hex[5], hex[6], hex[7]],
                );
            }
        }
        mesh.rebuild_cell_faces_csr();
        mesh.compute_graph_coloring();
        mesh.compute_wall_distances();
        Ok(mesh)
    }
}

fn push_quad(
    mesh: &mut UnstructuredMesh3D,
    owner: usize,
    neighbor: Option<usize>,
    bc: FaceBoundary3D,
    owner_center: [f64; 3],
    q: [usize; 4],
) {
    let p = [
        mesh.vertices[q[0]],
        mesh.vertices[q[1]],
        mesh.vertices[q[2]],
        mesh.vertices[q[3]],
    ];
    let fc = [
        0.25 * (p[0][0] + p[1][0] + p[2][0] + p[3][0]),
        0.25 * (p[0][1] + p[1][1] + p[2][1] + p[3][1]),
        0.25 * (p[0][2] + p[1][2] + p[2][2] + p[3][2]),
    ];
    let d1 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
    let d2 = [p[3][0] - p[1][0], p[3][1] - p[1][1], p[3][2] - p[1][2]];
    let mut sv = [
        0.5 * (d1[1] * d2[2] - d1[2] * d2[1]),
        0.5 * (d1[2] * d2[0] - d1[0] * d2[2]),
        0.5 * (d1[0] * d2[1] - d1[1] * d2[0]),
    ];
    let area = (sv[0] * sv[0] + sv[1] * sv[1] + sv[2] * sv[2]).sqrt();
    if area <= 1.0e-24 {
        return;
    }
    let dot_out = (fc[0] - owner_center[0]) * sv[0]
        + (fc[1] - owner_center[1]) * sv[1]
        + (fc[2] - owner_center[2]) * sv[2];
    if dot_out < 0.0 {
        sv = [-sv[0], -sv[1], -sv[2]];
    }
    let normal = [sv[0] / area, sv[1] / area, sv[2] / area];
    mesh.push_face(owner, neighbor, bc, fc, normal, area);
}

fn hex_geometry(verts: &[[f64; 3]], hex: [usize; 8]) -> ([f64; 3], f64, [f64; 3], [f64; 3]) {
    let mut center = [0.0; 3];
    let mut min_b = [f64::INFINITY; 3];
    let mut max_b = [f64::NEG_INFINITY; 3];
    for &vi in &hex {
        let p = verts[vi];
        for d in 0..3 {
            center[d] += 0.125 * p[d];
            min_b[d] = min_b[d].min(p[d]);
            max_b[d] = max_b[d].max(p[d]);
        }
    }
    let quads = [
        [hex[0], hex[3], hex[2], hex[1]],
        [hex[4], hex[5], hex[6], hex[7]],
        [hex[0], hex[1], hex[5], hex[4]],
        [hex[3], hex[7], hex[6], hex[2]],
        [hex[0], hex[4], hex[7], hex[3]],
        [hex[1], hex[2], hex[6], hex[5]],
    ];
    let mut vol = 0.0_f64;
    for q in quads {
        let p = [verts[q[0]], verts[q[1]], verts[q[2]], verts[q[3]]];
        let fc = [
            0.25 * (p[0][0] + p[1][0] + p[2][0] + p[3][0]),
            0.25 * (p[0][1] + p[1][1] + p[2][1] + p[3][1]),
            0.25 * (p[0][2] + p[1][2] + p[2][2] + p[3][2]),
        ];
        let d1 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let d2 = [p[3][0] - p[1][0], p[3][1] - p[1][1], p[3][2] - p[1][2]];
        let sv = [
            0.5 * (d1[1] * d2[2] - d1[2] * d2[1]),
            0.5 * (d1[2] * d2[0] - d1[0] * d2[2]),
            0.5 * (d1[0] * d2[1] - d1[1] * d2[0]),
        ];
        let sign = if (fc[0] - center[0]) * sv[0]
            + (fc[1] - center[1]) * sv[1]
            + (fc[2] - center[2]) * sv[2]
            >= 0.0
        {
            1.0
        } else {
            -1.0
        };
        vol += sign * (fc[0] * sv[0] + fc[1] * sv[1] + fc[2] * sv[2]) / 3.0;
    }
    (center, vol.abs().max(1.0e-24), min_b, max_b)
}
