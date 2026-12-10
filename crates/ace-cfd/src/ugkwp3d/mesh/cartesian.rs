use crate::CfdError;

use super::{FaceBoundary3D, UnstructuredMesh3D};

impl UnstructuredMesh3D {
    /// Builds a uniform Cartesian hexahedral box mesh with `dims = [nx, ny, nz]` and
    /// outer boundaries `[x_min, x_max, y_min, y_max, z_min, z_max]`.
    pub fn cartesian_box(
        min: [f64; 3],
        max: [f64; 3],
        dims: [usize; 3],
        bcs: [FaceBoundary3D; 6],
    ) -> Result<Self, CfdError> {
        let [nx, ny, nz] = dims;
        if nx == 0
            || ny == 0
            || nz == 0
            || (0..3).any(|d| !min[d].is_finite() || !max[d].is_finite() || max[d] <= min[d])
        {
            return Err(CfdError::Configuration(
                "invalid Cartesian box dimensions or bounds".into(),
            ));
        }
        let dx = (max[0] - min[0]) / nx as f64;
        let dy = (max[1] - min[1]) / ny as f64;
        let dz = (max[2] - min[2]) / nz as f64;
        let n_cells = nx * ny * nz;
        let idx = |i: usize, j: usize, k: usize| (k * ny + j) * nx + i;
        let v_idx = |i: usize, j: usize, k: usize| (k * (ny + 1) + j) * (nx + 1) + i;

        let mut vertices = Vec::with_capacity((nx + 1) * (ny + 1) * (nz + 1));
        for k in 0..=nz {
            for j in 0..=ny {
                for i in 0..=nx {
                    vertices.push([
                        min[0] + i as f64 * dx,
                        min[1] + j as f64 * dy,
                        min[2] + k as f64 * dz,
                    ]);
                }
            }
        }

        let mut cell_centers = Vec::with_capacity(n_cells);
        let cell_volumes = vec![dx * dy * dz; n_cells];
        let mut cell_min_bounds = Vec::with_capacity(n_cells);
        let mut cell_max_bounds = Vec::with_capacity(n_cells);
        let mut cell_hex_vertices = Vec::with_capacity(n_cells);
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let x0 = min[0] + i as f64 * dx;
                    let y0 = min[1] + j as f64 * dy;
                    let z0 = min[2] + k as f64 * dz;
                    cell_centers.push([x0 + 0.5 * dx, y0 + 0.5 * dy, z0 + 0.5 * dz]);
                    cell_min_bounds.push([x0, y0, z0]);
                    cell_max_bounds.push([x0 + dx, y0 + dy, z0 + dz]);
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

        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let c = idx(i, j, k);
                    let x0 = min[0] + i as f64 * dx;
                    let y0 = min[1] + j as f64 * dy;
                    let z0 = min[2] + k as f64 * dz;
                    if i + 1 < nx {
                        mesh.push_face(
                            c,
                            Some(idx(i + 1, j, k)),
                            FaceBoundary3D::Interior,
                            [x0 + dx, y0 + 0.5 * dy, z0 + 0.5 * dz],
                            [1.0, 0.0, 0.0],
                            dy * dz,
                        );
                    }
                    if j + 1 < ny {
                        mesh.push_face(
                            c,
                            Some(idx(i, j + 1, k)),
                            FaceBoundary3D::Interior,
                            [x0 + 0.5 * dx, y0 + dy, z0 + 0.5 * dz],
                            [0.0, 1.0, 0.0],
                            dx * dz,
                        );
                    }
                    if k + 1 < nz {
                        mesh.push_face(
                            c,
                            Some(idx(i, j, k + 1)),
                            FaceBoundary3D::Interior,
                            [x0 + 0.5 * dx, y0 + 0.5 * dy, z0 + dz],
                            [0.0, 0.0, 1.0],
                            dx * dy,
                        );
                    }
                }
            }
        }

        add_box_boundaries(min, max, dims, bcs, &mut mesh);
        mesh.rebuild_cell_faces_csr();
        mesh.compute_graph_coloring();
        mesh.compute_wall_distances();
        Ok(mesh)
    }
}

fn add_box_boundaries(
    min: [f64; 3],
    max: [f64; 3],
    dims: [usize; 3],
    bcs: [FaceBoundary3D; 6],
    mesh: &mut UnstructuredMesh3D,
) {
    let [nx, ny, nz] = dims;
    let dx = (max[0] - min[0]) / nx as f64;
    let dy = (max[1] - min[1]) / ny as f64;
    let dz = (max[2] - min[2]) / nz as f64;
    let len = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
    let idx = |i: usize, j: usize, k: usize| (k * ny + j) * nx + i;

    let px = matches!(bcs[0], FaceBoundary3D::Periodic { .. })
        && matches!(bcs[1], FaceBoundary3D::Periodic { .. });
    for k in 0..nz {
        for j in 0..ny {
            let y = min[1] + (j as f64 + 0.5) * dy;
            let z = min[2] + (k as f64 + 0.5) * dz;
            let fl = mesh.push_face(
                idx(0, j, k),
                None,
                bcs[0],
                [min[0], y, z],
                [-1.0, 0.0, 0.0],
                dy * dz,
            );
            let fr = mesh.push_face(
                idx(nx - 1, j, k),
                None,
                bcs[1],
                [max[0], y, z],
                [1.0, 0.0, 0.0],
                dy * dz,
            );
            if px {
                mesh.face_boundary[fl] = FaceBoundary3D::Periodic {
                    partner_face: fr,
                    shift: [len[0], 0.0, 0.0],
                };
                mesh.face_boundary[fr] = FaceBoundary3D::Periodic {
                    partner_face: fl,
                    shift: [-len[0], 0.0, 0.0],
                };
            }
        }
    }
    let py = matches!(bcs[2], FaceBoundary3D::Periodic { .. })
        && matches!(bcs[3], FaceBoundary3D::Periodic { .. });
    for k in 0..nz {
        for i in 0..nx {
            let x = min[0] + (i as f64 + 0.5) * dx;
            let z = min[2] + (k as f64 + 0.5) * dz;
            let fb = mesh.push_face(
                idx(i, 0, k),
                None,
                bcs[2],
                [x, min[1], z],
                [0.0, -1.0, 0.0],
                dx * dz,
            );
            let ft = mesh.push_face(
                idx(i, ny - 1, k),
                None,
                bcs[3],
                [x, max[1], z],
                [0.0, 1.0, 0.0],
                dx * dz,
            );
            if py {
                mesh.face_boundary[fb] = FaceBoundary3D::Periodic {
                    partner_face: ft,
                    shift: [0.0, len[1], 0.0],
                };
                mesh.face_boundary[ft] = FaceBoundary3D::Periodic {
                    partner_face: fb,
                    shift: [0.0, -len[1], 0.0],
                };
            }
        }
    }
    let pz = matches!(bcs[4], FaceBoundary3D::Periodic { .. })
        && matches!(bcs[5], FaceBoundary3D::Periodic { .. });
    for j in 0..ny {
        for i in 0..nx {
            let x = min[0] + (i as f64 + 0.5) * dx;
            let y = min[1] + (j as f64 + 0.5) * dy;
            let f0 = mesh.push_face(
                idx(i, j, 0),
                None,
                bcs[4],
                [x, y, min[2]],
                [0.0, 0.0, -1.0],
                dx * dy,
            );
            let f1 = mesh.push_face(
                idx(i, j, nz - 1),
                None,
                bcs[5],
                [x, y, max[2]],
                [0.0, 0.0, 1.0],
                dx * dy,
            );
            if pz {
                mesh.face_boundary[f0] = FaceBoundary3D::Periodic {
                    partner_face: f1,
                    shift: [0.0, 0.0, len[2]],
                };
                mesh.face_boundary[f1] = FaceBoundary3D::Periodic {
                    partner_face: f0,
                    shift: [0.0, 0.0, -len[2]],
                };
            }
        }
    }
}
