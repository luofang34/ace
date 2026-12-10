use crate::CfdError;

use super::{FaceBoundary3D, UnstructuredMesh3D};

impl UnstructuredMesh3D {
    /// Builds a wall-clustered Cartesian channel with hyperbolic-tangent stretching in `y` (`beta_y >= 0`).
    pub fn stretched_channel(
        min: [f64; 3],
        max: [f64; 3],
        dims: [usize; 3],
        beta_y: f64,
        bcs: [FaceBoundary3D; 6],
    ) -> Result<Self, CfdError> {
        let [nx, ny, nz] = dims;
        if nx == 0
            || ny == 0
            || nz == 0
            || !beta_y.is_finite()
            || beta_y < 0.0
            || (0..3).any(|d| !min[d].is_finite() || !max[d].is_finite() || max[d] <= min[d])
        {
            return Err(CfdError::Configuration(
                "invalid stretched_channel dimensions or stretching parameter".into(),
            ));
        }
        let x_nodes: Vec<f64> = (0..=nx)
            .map(|i| min[0] + (max[0] - min[0]) * (i as f64 / nx as f64))
            .collect();
        let z_nodes: Vec<f64> = (0..=nz)
            .map(|k| min[2] + (max[2] - min[2]) * (k as f64 / nz as f64))
            .collect();
        let y_nodes: Vec<f64> = (0..=ny)
            .map(|j| {
                let eta = j as f64 / ny as f64;
                let s = if beta_y > 1.0e-8 {
                    0.5 * (1.0 + (beta_y * (2.0 * eta - 1.0)).tanh() / beta_y.tanh())
                } else {
                    eta
                };
                min[1] + (max[1] - min[1]) * s
            })
            .collect();
        build_structured_hex_box(&x_nodes, &y_nodes, &z_nodes, bcs)
    }
}

fn build_structured_hex_box(
    x_nodes: &[f64],
    y_nodes: &[f64],
    z_nodes: &[f64],
    bcs: [FaceBoundary3D; 6],
) -> Result<UnstructuredMesh3D, CfdError> {
    let nx = x_nodes.len() - 1;
    let ny = y_nodes.len() - 1;
    let nz = z_nodes.len() - 1;
    let n_cells = nx * ny * nz;
    let idx = |i: usize, j: usize, k: usize| (k * ny + j) * nx + i;
    let v_idx = |i: usize, j: usize, k: usize| (k * (ny + 1) + j) * (nx + 1) + i;

    let mut vertices = Vec::with_capacity((nx + 1) * (ny + 1) * (nz + 1));
    for &z in z_nodes {
        for &y in y_nodes {
            for &x in x_nodes {
                vertices.push([x, y, z]);
            }
        }
    }
    let mut cell_centers = Vec::with_capacity(n_cells);
    let mut cell_volumes = Vec::with_capacity(n_cells);
    let mut cell_min_bounds = Vec::with_capacity(n_cells);
    let mut cell_max_bounds = Vec::with_capacity(n_cells);
    let mut cell_hex_vertices = Vec::with_capacity(n_cells);
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let (x0, x1) = (x_nodes[i], x_nodes[i + 1]);
                let (y0, y1) = (y_nodes[j], y_nodes[j + 1]);
                let (z0, z1) = (z_nodes[k], z_nodes[k + 1]);
                cell_centers.push([0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)]);
                cell_volumes.push((x1 - x0) * (y1 - y0) * (z1 - z0));
                cell_min_bounds.push([x0, y0, z0]);
                cell_max_bounds.push([x1, y1, z1]);
                cell_hex_vertices.push([
                    v_idx(i, j, k),
                    v_idx(i + 1, j, k),
                    v_idx(i + 1, j + 1, k),
                    v_idx(i, j + 1, k),
                    v_idx(i, j, k + 1),
                    v_idx(i + 1, j, k + 1),
                    v_idx(i + 1, j + 1, k + 1),
                    v_idx(i, j + 1, k + 1),
                ]);
            }
        }
    }
    let mut mesh = UnstructuredMesh3D {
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
    for k in 0..nz {
        let dz = z_nodes[k + 1] - z_nodes[k];
        let zc = 0.5 * (z_nodes[k] + z_nodes[k + 1]);
        for j in 0..ny {
            let dy = y_nodes[j + 1] - y_nodes[j];
            let yc = 0.5 * (y_nodes[j] + y_nodes[j + 1]);
            for i in 0..nx {
                let dx = x_nodes[i + 1] - x_nodes[i];
                let xc = 0.5 * (x_nodes[i] + x_nodes[i + 1]);
                let c = idx(i, j, k);
                if i + 1 < nx {
                    mesh.push_face(
                        c,
                        Some(idx(i + 1, j, k)),
                        FaceBoundary3D::Interior,
                        [x_nodes[i + 1], yc, zc],
                        [1.0, 0.0, 0.0],
                        dy * dz,
                    );
                }
                if j + 1 < ny {
                    mesh.push_face(
                        c,
                        Some(idx(i, j + 1, k)),
                        FaceBoundary3D::Interior,
                        [xc, y_nodes[j + 1], zc],
                        [0.0, 1.0, 0.0],
                        dx * dz,
                    );
                }
                if k + 1 < nz {
                    mesh.push_face(
                        c,
                        Some(idx(i, j, k + 1)),
                        FaceBoundary3D::Interior,
                        [xc, yc, z_nodes[k + 1]],
                        [0.0, 0.0, 1.0],
                        dx * dy,
                    );
                }
            }
        }
    }
    let len_x = x_nodes[nx] - x_nodes[0];
    let len_y = y_nodes[ny] - y_nodes[0];
    let len_z = z_nodes[nz] - z_nodes[0];
    let px = matches!(bcs[0], FaceBoundary3D::Periodic { .. })
        && matches!(bcs[1], FaceBoundary3D::Periodic { .. });
    for k in 0..nz {
        let (dz, zc) = (
            z_nodes[k + 1] - z_nodes[k],
            0.5 * (z_nodes[k] + z_nodes[k + 1]),
        );
        for j in 0..ny {
            let (dy, yc) = (
                y_nodes[j + 1] - y_nodes[j],
                0.5 * (y_nodes[j] + y_nodes[j + 1]),
            );
            let fl = mesh.push_face(
                idx(0, j, k),
                None,
                bcs[0],
                [x_nodes[0], yc, zc],
                [-1.0, 0.0, 0.0],
                dy * dz,
            );
            let fr = mesh.push_face(
                idx(nx - 1, j, k),
                None,
                bcs[1],
                [x_nodes[nx], yc, zc],
                [1.0, 0.0, 0.0],
                dy * dz,
            );
            if px {
                mesh.face_boundary[fl] = FaceBoundary3D::Periodic {
                    partner_face: fr,
                    shift: [len_x, 0.0, 0.0],
                };
                mesh.face_boundary[fr] = FaceBoundary3D::Periodic {
                    partner_face: fl,
                    shift: [-len_x, 0.0, 0.0],
                };
            }
        }
    }
    let py = matches!(bcs[2], FaceBoundary3D::Periodic { .. })
        && matches!(bcs[3], FaceBoundary3D::Periodic { .. });
    for k in 0..nz {
        let (dz, zc) = (
            z_nodes[k + 1] - z_nodes[k],
            0.5 * (z_nodes[k] + z_nodes[k + 1]),
        );
        for i in 0..nx {
            let (dx, xc) = (
                x_nodes[i + 1] - x_nodes[i],
                0.5 * (x_nodes[i] + x_nodes[i + 1]),
            );
            let fb = mesh.push_face(
                idx(i, 0, k),
                None,
                bcs[2],
                [xc, y_nodes[0], zc],
                [0.0, -1.0, 0.0],
                dx * dz,
            );
            let ft = mesh.push_face(
                idx(i, ny - 1, k),
                None,
                bcs[3],
                [xc, y_nodes[ny], zc],
                [0.0, 1.0, 0.0],
                dx * dz,
            );
            if py {
                mesh.face_boundary[fb] = FaceBoundary3D::Periodic {
                    partner_face: ft,
                    shift: [0.0, len_y, 0.0],
                };
                mesh.face_boundary[ft] = FaceBoundary3D::Periodic {
                    partner_face: fb,
                    shift: [0.0, -len_y, 0.0],
                };
            }
        }
    }
    let pz = matches!(bcs[4], FaceBoundary3D::Periodic { .. })
        && matches!(bcs[5], FaceBoundary3D::Periodic { .. });
    for j in 0..ny {
        let (dy, yc) = (
            y_nodes[j + 1] - y_nodes[j],
            0.5 * (y_nodes[j] + y_nodes[j + 1]),
        );
        for i in 0..nx {
            let (dx, xc) = (
                x_nodes[i + 1] - x_nodes[i],
                0.5 * (x_nodes[i] + x_nodes[i + 1]),
            );
            let f0 = mesh.push_face(
                idx(i, j, 0),
                None,
                bcs[4],
                [xc, yc, z_nodes[0]],
                [0.0, 0.0, -1.0],
                dx * dy,
            );
            let f1 = mesh.push_face(
                idx(i, j, nz - 1),
                None,
                bcs[5],
                [xc, yc, z_nodes[nz]],
                [0.0, 0.0, 1.0],
                dx * dy,
            );
            if pz {
                mesh.face_boundary[f0] = FaceBoundary3D::Periodic {
                    partner_face: f1,
                    shift: [0.0, 0.0, len_z],
                };
                mesh.face_boundary[f1] = FaceBoundary3D::Periodic {
                    partner_face: f0,
                    shift: [0.0, 0.0, -len_z],
                };
            }
        }
    }
    mesh.rebuild_cell_faces_csr();
    mesh.compute_graph_coloring();
    mesh.compute_wall_distances();
    Ok(mesh)
}
