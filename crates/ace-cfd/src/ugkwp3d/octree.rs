use std::collections::{BTreeMap, HashMap};

use crate::CfdError;

use super::mesh::{FaceBoundary3D, IbmGhostCell, UnstructuredMesh3D};

mod bodies;
pub use bodies::{
    BodySdf3D, CylinderZBody3D, FlappingEllipsoid3D, NacaAirfoilSlab3D, SphereBody3D,
};

/// Configuration for 2:1 balanced octree AMR + sharp-interface immersed boundary mesh generation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OctreeAmrConfig {
    /// Minimum Cartesian domain corner `[x, y, z]` in metres.
    pub bounds_min: [f64; 3],
    /// Maximum Cartesian domain corner `[x, y, z]` in metres.
    pub bounds_max: [f64; 3],
    /// Coarse root grid subdivisions `[nx0, ny0, nz0]` at level 0.
    pub root_dims: [usize; 3],
    /// Maximum AMR refinement level (`0..=6`).
    pub max_level: u8,
    /// Refine any leaf within `refine_band_factor * cell_diagonal` of the body surface.
    pub refine_band_factor: f64,
    /// When true, keeps Z unsplit (`nz(L) == root_dims[2]`) so 2D flows run inside the 3D kernel.
    pub z_slab_2d: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct CellKey {
    level: u8,
    ix: usize,
    iy: usize,
    iz: usize,
}

impl CellKey {
    fn dims(config: OctreeAmrConfig, level: u8) -> [usize; 3] {
        let s = 1usize << level;
        let nz = if config.z_slab_2d {
            config.root_dims[2]
        } else {
            config.root_dims[2] * s
        };
        [config.root_dims[0] * s, config.root_dims[1] * s, nz]
    }

    fn bounds(self, config: OctreeAmrConfig) -> ([f64; 3], [f64; 3]) {
        let dims = Self::dims(config, self.level);
        let dx = (config.bounds_max[0] - config.bounds_min[0]) / dims[0] as f64;
        let dy = (config.bounds_max[1] - config.bounds_min[1]) / dims[1] as f64;
        let dz = (config.bounds_max[2] - config.bounds_min[2]) / dims[2] as f64;
        let min = [
            config.bounds_min[0] + self.ix as f64 * dx,
            config.bounds_min[1] + self.iy as f64 * dy,
            config.bounds_min[2] + self.iz as f64 * dz,
        ];
        (min, [min[0] + dx, min[1] + dy, min[2] + dz])
    }

    fn center(self, config: OctreeAmrConfig) -> [f64; 3] {
        let (min, max) = self.bounds(config);
        [
            0.5 * (min[0] + max[0]),
            0.5 * (min[1] + max[1]),
            0.5 * (min[2] + max[2]),
        ]
    }

    fn parent(self, z_slab_2d: bool) -> Option<Self> {
        if self.level == 0 {
            return None;
        }
        Some(Self {
            level: self.level - 1,
            ix: self.ix >> 1,
            iy: self.iy >> 1,
            iz: if z_slab_2d { self.iz } else { self.iz >> 1 },
        })
    }

    fn children(self, z_slab_2d: bool) -> Vec<Self> {
        let nl = self.level + 1;
        let mut out = Vec::with_capacity(if z_slab_2d { 4 } else { 8 });
        let z_range = if z_slab_2d {
            self.iz..=self.iz
        } else {
            (2 * self.iz)..=(2 * self.iz + 1)
        };
        for kz in z_range {
            for jy in (2 * self.iy)..=(2 * self.iy + 1) {
                for ix in (2 * self.ix)..=(2 * self.ix + 1) {
                    out.push(Self {
                        level: nl,
                        ix,
                        iy: jy,
                        iz: kz,
                    });
                }
            }
        }
        out
    }
}

/// Builds a 2:1 balanced octree (or Z-slab quadtree) mesh with exact split interior faces and IBM ghost cells.
pub fn build_octree_mesh(
    config: OctreeAmrConfig,
    body: &dyn BodySdf3D,
    time_s: f64,
    outer_bcs: [FaceBoundary3D; 6],
) -> Result<UnstructuredMesh3D, CfdError> {
    if config.max_level > 6 || config.root_dims.contains(&0) {
        return Err(CfdError::Configuration(
            "invalid OctreeAmrConfig root_dims or max_level > 6".into(),
        ));
    }
    let mut leaves: BTreeMap<CellKey, ()> = BTreeMap::new();
    for k in 0..config.root_dims[2] {
        for j in 0..config.root_dims[1] {
            for i in 0..config.root_dims[0] {
                leaves.insert(
                    CellKey {
                        level: 0,
                        ix: i,
                        iy: j,
                        iz: k,
                    },
                    (),
                );
            }
        }
    }

    for level in 0..config.max_level {
        let candidates: Vec<CellKey> = leaves
            .keys()
            .copied()
            .filter(|k| k.level == level)
            .collect();
        for key in candidates {
            let (min, max) = key.bounds(config);
            let c = key.center(config);
            let diag =
                ((max[0] - min[0]).powi(2) + (max[1] - min[1]).powi(2) + (max[2] - min[2]).powi(2))
                    .sqrt();
            if body.signed_distance(c, time_s).abs() <= config.refine_band_factor * diag {
                leaves.remove(&key);
                for ch in key.children(config.z_slab_2d) {
                    leaves.insert(ch, ());
                }
            }
        }
    }

    enforce_two_to_one_balance(config, &mut leaves);

    let ordered_keys: Vec<CellKey> = leaves.keys().copied().collect();
    let key_to_id: BTreeMap<CellKey, usize> = ordered_keys
        .iter()
        .enumerate()
        .map(|(id, &k)| (k, id))
        .collect();
    let n_cells = ordered_keys.len();
    let mut cell_centers = Vec::with_capacity(n_cells);
    let mut cell_volumes = Vec::with_capacity(n_cells);
    let mut cell_min_bounds = Vec::with_capacity(n_cells);
    let mut cell_max_bounds = Vec::with_capacity(n_cells);
    let mut cell_is_solid = Vec::with_capacity(n_cells);
    let mut vertices = Vec::new();
    let mut vertex_map: HashMap<[i64; 3], usize> = HashMap::new();
    let mut cell_hex_vertices = Vec::with_capacity(n_cells);

    for &k in &ordered_keys {
        let (min, max) = k.bounds(config);
        let c = k.center(config);
        cell_centers.push(c);
        cell_volumes.push((max[0] - min[0]) * (max[1] - min[1]) * (max[2] - min[2]));
        cell_min_bounds.push(min);
        cell_max_bounds.push(max);
        cell_is_solid.push(body.signed_distance(c, time_s) <= 0.0);
        let corners = [
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [min[0], max[1], min[2]],
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ];
        let hex = std::array::from_fn(|ci| {
            let p = corners[ci];
            let q = [
                (p[0] * 1.0e9).round() as i64,
                (p[1] * 1.0e9).round() as i64,
                (p[2] * 1.0e9).round() as i64,
            ];
            *vertex_map.entry(q).or_insert_with(|| {
                let id = vertices.len();
                vertices.push(p);
                id
            })
        });
        cell_hex_vertices.push(hex);
    }

    let mut mesh = UnstructuredMesh3D {
        cell_centers,
        cell_volumes,
        cell_min_bounds,
        cell_max_bounds,
        cell_is_solid,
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
    };

    extract_balanced_faces(config, &ordered_keys, &key_to_id, outer_bcs, &mut mesh);
    mesh.rebuild_cell_faces_csr();
    build_ibm_ghosts(&mut mesh, body, time_s);
    mesh.compute_graph_coloring();
    mesh.compute_wall_distances();
    Ok(mesh)
}

fn find_containing_leaf(
    key: CellKey,
    leaves: &BTreeMap<CellKey, ()>,
    z_slab: bool,
) -> Option<CellKey> {
    let mut cur = Some(key);
    while let Some(k) = cur {
        if leaves.contains_key(&k) {
            return Some(k);
        }
        cur = k.parent(z_slab);
    }
    None
}

fn enforce_two_to_one_balance(config: OctreeAmrConfig, leaves: &mut BTreeMap<CellKey, ()>) {
    loop {
        let mut to_split = Vec::new();
        for &k in leaves.keys() {
            let dims = CellKey::dims(config, k.level);
            for (dx, dy, dz) in [
                (-1_isize, 0, 0),
                (1, 0, 0),
                (0, -1, 0),
                (0, 1, 0),
                (0, 0, -1),
                (0, 0, 1),
            ] {
                let Some(nx) = k.ix.checked_add_signed(dx).filter(|&v| v < dims[0]) else {
                    continue;
                };
                let Some(ny) = k.iy.checked_add_signed(dy).filter(|&v| v < dims[1]) else {
                    continue;
                };
                let Some(nz) = k.iz.checked_add_signed(dz).filter(|&v| v < dims[2]) else {
                    continue;
                };
                let nb_same = CellKey {
                    level: k.level,
                    ix: nx,
                    iy: ny,
                    iz: nz,
                };
                if let Some(anc) = find_containing_leaf(nb_same, leaves, config.z_slab_2d)
                    && anc.level + 1 < k.level
                {
                    to_split.push(anc);
                }
            }
        }
        if to_split.is_empty() {
            break;
        }
        for anc in to_split {
            if leaves.remove(&anc).is_some() {
                for ch in anc.children(config.z_slab_2d) {
                    leaves.insert(ch, ());
                }
            }
        }
    }
}

fn extract_balanced_faces(
    config: OctreeAmrConfig,
    ordered_keys: &[CellKey],
    key_to_id: &BTreeMap<CellKey, usize>,
    outer_bcs: [FaceBoundary3D; 6],
    mesh: &mut UnstructuredMesh3D,
) {
    let dirs: [(isize, isize, isize, [f64; 3], usize); 6] = [
        (-1, 0, 0, [-1.0, 0.0, 0.0], 0),
        (1, 0, 0, [1.0, 0.0, 0.0], 1),
        (0, -1, 0, [0.0, -1.0, 0.0], 2),
        (0, 1, 0, [0.0, 1.0, 0.0], 3),
        (0, 0, -1, [0.0, 0.0, -1.0], 4),
        (0, 0, 1, [0.0, 0.0, 1.0], 5),
    ];

    for (cid, &k) in ordered_keys.iter().enumerate() {
        let dims = CellKey::dims(config, k.level);
        let (min, max) = k.bounds(config);
        let sx = max[0] - min[0];
        let sy = max[1] - min[1];
        let sz = max[2] - min[2];
        let c = [
            0.5 * (min[0] + max[0]),
            0.5 * (min[1] + max[1]),
            0.5 * (min[2] + max[2]),
        ];

        for &(dx, dy, dz, normal, dir_idx) in &dirs {
            let (f_center, f_area) = match dir_idx {
                0 => ([min[0], c[1], c[2]], sy * sz),
                1 => ([max[0], c[1], c[2]], sy * sz),
                2 => ([c[0], min[1], c[2]], sx * sz),
                3 => ([c[0], max[1], c[2]], sx * sz),
                4 => ([c[0], c[1], min[2]], sx * sy),
                _ => ([c[0], c[1], max[2]], sx * sy),
            };
            let nx = k.ix.checked_add_signed(dx).filter(|&v| v < dims[0]);
            let ny = k.iy.checked_add_signed(dy).filter(|&v| v < dims[1]);
            let nz = k.iz.checked_add_signed(dz).filter(|&v| v < dims[2]);
            let (Some(nx), Some(ny), Some(nz)) = (nx, ny, nz) else {
                mesh.push_face(cid, None, outer_bcs[dir_idx], f_center, normal, f_area);
                continue;
            };
            let nb_same = CellKey {
                level: k.level,
                ix: nx,
                iy: ny,
                iz: nz,
            };
            if let Some(&nb_id) = key_to_id.get(&nb_same) {
                if cid < nb_id {
                    mesh.push_face(
                        cid,
                        Some(nb_id),
                        FaceBoundary3D::Interior,
                        f_center,
                        normal,
                        f_area,
                    );
                }
            } else {
                let mut cur = nb_same.parent(config.z_slab_2d);
                while let Some(anc) = cur {
                    if let Some(&nb_id) = key_to_id.get(&anc) {
                        mesh.push_face(
                            cid,
                            Some(nb_id),
                            FaceBoundary3D::Interior,
                            f_center,
                            normal,
                            f_area,
                        );
                        break;
                    }
                    cur = anc.parent(config.z_slab_2d);
                }
            }
        }
    }
}

fn build_ibm_ghosts(mesh: &mut UnstructuredMesh3D, body: &dyn BodySdf3D, time_s: f64) {
    let mut ghosts = Vec::new();
    for cell in 0..mesh.num_cells() {
        if !mesh.cell_is_solid[cell] {
            continue;
        }
        let mut fluid_neighbors = Vec::new();
        for &fid in mesh.cell_faces(cell) {
            let nb = if mesh.face_owner[fid] == cell {
                mesh.face_neighbor[fid]
            } else {
                Some(mesh.face_owner[fid])
            };
            if let Some(nb_id) = nb
                && !mesh.cell_is_solid[nb_id]
            {
                fluid_neighbors.push(nb_id);
            }
        }
        if fluid_neighbors.is_empty() {
            continue;
        }
        let p = mesh.cell_centers[cell];
        let d = body.signed_distance(p, time_s).abs();
        let n = body.surface_normal(p, time_s);
        let boundary_point = [p[0] + d * n[0], p[1] + d * n[1], p[2] + d * n[2]];
        let probe = mesh.cell_size(cell).max(d);
        let mirror_point = [
            boundary_point[0] + probe * n[0],
            boundary_point[1] + probe * n[1],
            boundary_point[2] + probe * n[2],
        ];
        let mut best_fluid = fluid_neighbors[0];
        let mut best_dist = f64::INFINITY;
        for nb_id in fluid_neighbors {
            let c = mesh.cell_centers[nb_id];
            let dd = (c[0] - mirror_point[0]).powi(2)
                + (c[1] - mirror_point[1]).powi(2)
                + (c[2] - mirror_point[2]).powi(2);
            if dd < best_dist {
                best_dist = dd;
                best_fluid = nb_id;
            }
        }
        ghosts.push(IbmGhostCell {
            cell,
            fluid_cell: best_fluid,
            mirror_point,
            boundary_point,
            outward_normal: n,
        });
    }
    mesh.ibm_ghosts = ghosts;
}
