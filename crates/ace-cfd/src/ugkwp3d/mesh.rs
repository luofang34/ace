use std::collections::{BTreeSet, VecDeque};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

mod annular;
mod cartesian;
mod stretched;
mod wedge;

pub use annular::{AnnularRdeMeshConfig, InletIsolatorRdeMeshConfig, UnwrappedRdeMeshConfig};

/// Boundary condition attached to a 3D mesh face or outer box side.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FaceBoundary3D {
    /// Internal shared face between `owner` and `neighbor`.
    Interior,
    /// Fixed-temperature wall with tangential velocity and diffuse/CLL accommodation $\sigma \in (0, 1]$.
    IsothermalWall {
        /// Wall temperature in K.
        temperature_k: f64,
        /// Wall velocity vector `[u, v, w]` in m/s.
        velocity: [f64; 3],
        /// Thermal/tangential accommodation coefficient in `(0, 1]`.
        accommodation: f64,
    },
    /// Zero-heat-flux adiabatic wall.
    AdiabaticWall {
        /// Wall velocity vector `[u, v, w]` in m/s.
        velocity: [f64; 3],
        /// Accommodation coefficient in `(0, 1]`.
        accommodation: f64,
    },
    /// Radiative equilibrium wall ($\epsilon \sigma_{\text{SB}} (T_w^4 - T_{\infty}^4) = q_w$).
    RadiativeWall {
        /// Surface emissivity in `(0, 1]`.
        emissivity: f64,
        /// Far-field radiative background temperature in K.
        ambient_temp_k: f64,
        /// Accommodation coefficient in `(0, 1]`.
        accommodation: f64,
    },
    /// Freestream characteristic inflow/outflow boundary.
    Farfield,
    /// Zero-gradient / supersonic outflow boundary.
    Outflow,
    /// Specular symmetry / 2D Z-slab side plane boundary.
    Symmetry,
    /// Periodic face linked to `partner_face` displaced by `shift = neighbor_center - owner_face_center`.
    Periodic {
        /// Matching periodic boundary face index on the opposite side.
        partner_face: usize,
        /// Periodic coordinate shift vector `x_partner - x_self` in metres.
        shift: [f64; 3],
    },
    /// Fixed supersonic inflow Dirichlet boundary.
    SupersonicInlet {
        /// Inflow static density in $\text{kg/m}^3$.
        density: f64,
        /// Inflow Cartesian velocity `[u, v, w]` in m/s.
        velocity: [f64; 3],
        /// Inflow static pressure in Pa.
        pressure: f64,
    },
    /// Characteristic subsonic static backpressure outflow.
    SubsonicPressureOutlet {
        /// Prescribed static backpressure in Pa.
        back_pressure_pa: f64,
    },
    /// Dynamic plenum micro-injector boundary (choked/subsonic inflow or shock-blocked cutoff).
    ChokedMicroInjector {
        /// Feed plenum total pressure in Pa.
        plenum_pressure_pa: f64,
        /// Feed plenum total temperature in K.
        plenum_temperature_k: f64,
        /// Effective orifice open area fraction `(0, 1]`.
        area_ratio: f64,
        /// Primary injected species index in `ReactiveMixture` (e.g. fuel/premix).
        injection_species_index: usize,
    },
}

impl FaceBoundary3D {
    /// Returns true if this face represents a physical solid wall.
    pub fn is_wall(self) -> bool {
        matches!(
            self,
            Self::IsothermalWall { .. } | Self::AdiabaticWall { .. } | Self::RadiativeWall { .. }
        )
    }
}

/// Immersed-boundary ghost cell inside a solid body adjacent to at least one fluid cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IbmGhostCell {
    /// Ghost solid cell index in `UnstructuredMesh3D`.
    pub cell: usize,
    /// Nearest fluid cell used as anchor for mirror-point reconstruction.
    pub fluid_cell: usize,
    /// Image mirror point strictly inside the fluid region.
    pub mirror_point: [f64; 3],
    /// Closest point on the immersed surface.
    pub boundary_point: [f64; 3],
    /// Unit outward normal pointing from solid into fluid.
    pub outward_normal: [f64; 3],
}

/// Structure-of-Arrays (SOA) cell-centered 3D unstructured / octree hexahedral mesh with flat CSR adjacency.
#[derive(Debug, Clone)]
pub struct UnstructuredMesh3D {
    /// Cell centroid coordinates `[x, y, z]` in metres.
    pub cell_centers: Vec<[f64; 3]>,
    /// Cell volumes in $\text{m}^3$.
    pub cell_volumes: Vec<f64>,
    /// Minimum AABB corner of each cell.
    pub cell_min_bounds: Vec<[f64; 3]>,
    /// Maximum AABB corner of each cell.
    pub cell_max_bounds: Vec<[f64; 3]>,
    /// True for solid cells masked out by an immersed body.
    pub cell_is_solid: Vec<bool>,
    /// Nearest distance from cell center to any solid wall in metres.
    pub cell_wall_distance: Vec<f64>,
    /// Owner cell index of each face.
    pub face_owner: Vec<usize>,
    /// Neighbor cell index of each face (`None` on physical/periodic boundaries).
    pub face_neighbor: Vec<Option<usize>>,
    /// Boundary tag for each face.
    pub face_boundary: Vec<FaceBoundary3D>,
    /// Face centroid coordinates `[x, y, z]` in metres.
    pub face_centers: Vec<[f64; 3]>,
    /// Unit normal pointing out of `face_owner` (into `face_neighbor`).
    pub face_normals: Vec<[f64; 3]>,
    /// Face area in $\text{m}^2$.
    pub face_areas: Vec<f64>,
    /// CSR offsets into `cell_face_indices` (`num_cells + 1`).
    pub cell_face_offsets: Vec<usize>,
    /// Flat CSR list of incident face indices per cell.
    pub cell_face_indices: Vec<usize>,
    /// Conflict-free cell color batches for deterministic parallel LU-SGS sweeps.
    pub color_groups: Vec<Vec<usize>>,
    /// Color rank index of each cell (`color_groups[cell_color_rank[c]]` contains `c`).
    pub cell_color_rank: Vec<usize>,
    /// Immersed ghost cells bordering fluid cells.
    pub ibm_ghosts: Vec<IbmGhostCell>,
    /// Unique vertex table for `.vtu` hexahedral export.
    pub vertices: Vec<[f64; 3]>,
    /// VTK hexahedron (`type="12"`) corner indices per cell.
    pub cell_hex_vertices: Vec<[usize; 8]>,
    /// Optional octree metadata populated for adaptive octree meshes.
    pub(crate) octree: Option<super::octree::OctreeMeta>,
}

impl UnstructuredMesh3D {
    /// Returns total cell count (fluid + immersed solid).
    pub fn num_cells(&self) -> usize {
        self.cell_centers.len()
    }

    /// Returns total face count (interior + boundary).
    pub fn num_faces(&self) -> usize {
        self.face_owner.len()
    }

    /// Returns the slice of incident face indices for `cell` in $O(1)$ without pointer indirection.
    pub fn cell_faces(&self, cell: usize) -> &[usize] {
        let start = self.cell_face_offsets.get(cell).copied().unwrap_or(0);
        let end = self
            .cell_face_offsets
            .get(cell + 1)
            .copied()
            .unwrap_or(start);
        self.cell_face_indices.get(start..end).unwrap_or(&[])
    }

    /// Characteristic cell linear size $\Delta h_i = V_i^{1/3}$.
    pub fn cell_size(&self, cell: usize) -> f64 {
        self.cell_volumes
            .get(cell)
            .copied()
            .unwrap_or(1.0)
            .cbrt()
            .max(1.0e-12)
    }

    /// Cell bounding extents `[\Delta x, \Delta y, \Delta z]` in metres.
    pub fn cell_extents(&self, cell: usize) -> [f64; 3] {
        let min = self.cell_min_bounds.get(cell).copied().unwrap_or([0.0; 3]);
        let max = self.cell_max_bounds.get(cell).copied().unwrap_or([1.0; 3]);
        [
            (max[0] - min[0]).max(1.0e-12),
            (max[1] - min[1]).max(1.0e-12),
            (max[2] - min[2]).max(1.0e-12),
        ]
    }

    /// Maximum edge length $\max(\Delta x, \Delta y, \Delta z)$ used for DES filter width.
    pub fn cell_max_edge(&self, cell: usize) -> f64 {
        let [dx, dy, dz] = self.cell_extents(cell);
        dx.max(dy).max(dz)
    }

    pub(crate) fn push_face(
        &mut self,
        owner: usize,
        neighbor: Option<usize>,
        boundary: FaceBoundary3D,
        center: [f64; 3],
        normal: [f64; 3],
        area: f64,
    ) -> usize {
        let fid = self.face_owner.len();
        self.face_owner.push(owner);
        self.face_neighbor.push(neighbor);
        self.face_boundary.push(boundary);
        self.face_centers.push(center);
        self.face_normals.push(normal);
        self.face_areas.push(area);
        fid
    }

    /// Rebuilds flat CSR cell-to-face adjacency from `face_owner` and `face_neighbor`.
    pub(crate) fn rebuild_cell_faces_csr(&mut self) {
        let n = self.num_cells();
        let mut counts = vec![0usize; n];
        for fid in 0..self.num_faces() {
            counts[self.face_owner[fid]] = counts[self.face_owner[fid]].wrapping_add(1);
            if let Some(nb) = self.face_neighbor[fid] {
                counts[nb] = counts[nb].wrapping_add(1);
            }
        }
        let mut offsets = Vec::with_capacity(n + 1);
        offsets.push(0);
        let mut total = 0usize;
        for &c in &counts {
            total += c;
            offsets.push(total);
        }
        let mut cursor = offsets[..n].to_vec();
        let mut indices = vec![0usize; total];
        for fid in 0..self.num_faces() {
            let o = self.face_owner[fid];
            indices[cursor[o]] = fid;
            cursor[o] = cursor[o].wrapping_add(1);
            if let Some(nb) = self.face_neighbor[fid] {
                indices[cursor[nb]] = fid;
                cursor[nb] = cursor[nb].wrapping_add(1);
            }
        }
        self.cell_face_offsets = offsets;
        self.cell_face_indices = indices;
    }

    /// Computes deterministic conflict-free BFS level-set hyperplane batches for parallel LU-SGS.
    pub fn compute_graph_coloring(&mut self) {
        let n = self.num_cells();
        if n == 0 {
            self.color_groups.clear();
            self.cell_color_rank.clear();
            return;
        }
        let mut level = vec![usize::MAX; n];
        let mut levels: Vec<Vec<usize>> = Vec::new();
        let mut queue = VecDeque::new();
        for start in 0..n {
            if level[start] != usize::MAX {
                continue;
            }
            level[start] = 0;
            queue.push_back(start);
            while let Some(c) = queue.pop_front() {
                let lvl = level[c];
                if levels.len() <= lvl {
                    levels.resize_with(lvl + 1, Vec::new);
                }
                levels[lvl].push(c);
                for &fid in self.cell_faces(c) {
                    let other = if self.face_owner[fid] == c {
                        self.face_neighbor[fid]
                    } else {
                        Some(self.face_owner[fid])
                    };
                    if let Some(nb) = other
                        && level[nb] == usize::MAX
                    {
                        level[nb] = lvl + 1;
                        queue.push_back(nb);
                    }
                }
            }
        }
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut rank = vec![usize::MAX; n];
        let mut used = BTreeSet::new();
        for batch in levels {
            let base = groups.len();
            let mut local_max = 0usize;
            for c in batch {
                used.clear();
                for &fid in self.cell_faces(c) {
                    let other = if self.face_owner[fid] == c {
                        self.face_neighbor[fid]
                    } else {
                        Some(self.face_owner[fid])
                    };
                    if let Some(nb) = other
                        && rank[nb] >= base
                        && rank[nb] != usize::MAX
                    {
                        used.insert(rank[nb] - base);
                    }
                }
                let mut sub = 0usize;
                while used.contains(&sub) {
                    sub = sub.wrapping_add(1);
                }
                rank[c] = base + sub;
                local_max = local_max.max(sub + 1);
            }
            groups.resize_with(base + local_max, Vec::new);
        }
        for (c, &r) in rank.iter().enumerate() {
            groups[r].push(c);
        }
        self.color_groups = groups;
        self.cell_color_rank = rank;
    }

    /// Computes nearest Euclidean distance from each cell centroid to physical/IBM walls in parallel.
    pub fn compute_wall_distances(&mut self) {
        let mut wall_pts: Vec<[f64; 3]> = self
            .face_boundary
            .iter()
            .enumerate()
            .filter_map(|(fid, bc)| bc.is_wall().then_some(self.face_centers[fid]))
            .collect();
        for ghost in &self.ibm_ghosts {
            wall_pts.push(ghost.boundary_point);
        }
        if wall_pts.is_empty() {
            self.cell_wall_distance.fill(1.0e6);
            return;
        }
        self.cell_wall_distance = self
            .cell_centers
            .par_iter()
            .map(|&p| {
                let mut best_sq = f64::INFINITY;
                for &wp in &wall_pts {
                    let dx = p[0] - wp[0];
                    let dy = p[1] - wp[1];
                    let dz = p[2] - wp[2];
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if d2 < best_sq {
                        best_sq = d2;
                    }
                }
                best_sq.sqrt().max(1.0e-12)
            })
            .collect();
    }

    /// Verifies discrete Geometric Conservation Law (GCL) closed-surface balance $\max_i \|\sum_{f\in\partial i} \mathbf{n}_f A_f\| / V_i^{2/3}$.
    pub fn max_gcl_error(&self) -> f64 {
        let mut sums = vec![[0.0_f64; 3]; self.num_cells()];
        for fid in 0..self.num_faces() {
            let o = self.face_owner[fid];
            let a = self.face_areas[fid];
            let n = self.face_normals[fid];
            for d in 0..3 {
                sums[o][d] += n[d] * a;
            }
            if let Some(nb) = self.face_neighbor[fid] {
                for d in 0..3 {
                    sums[nb][d] -= n[d] * a;
                }
            }
        }
        sums.iter()
            .enumerate()
            .map(|(i, s)| {
                let mag = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt();
                mag / self.cell_volumes[i].powf(2.0 / 3.0).max(1.0e-30)
            })
            .fold(0.0_f64, f64::max)
    }

    /// Checks whether `pos` lies inside convex `cell` via fast AABB rejection + exact face half-spaces.
    pub fn contains_point(&self, cell: usize, pos: [f64; 3]) -> bool {
        let min = self.cell_min_bounds[cell];
        let max = self.cell_max_bounds[cell];
        let eps = 1.0e-9 * self.cell_size(cell);
        if pos[0] < min[0] - eps
            || pos[0] > max[0] + eps
            || pos[1] < min[1] - eps
            || pos[1] > max[1] + eps
            || pos[2] < min[2] - eps
            || pos[2] > max[2] + eps
        {
            return false;
        }
        for &fid in self.cell_faces(cell) {
            let sign = if self.face_owner[fid] == cell {
                1.0
            } else {
                -1.0
            };
            let fc = self.face_centers[fid];
            let n = self.face_normals[fid];
            let dist = sign
                * ((pos[0] - fc[0]) * n[0] + (pos[1] - fc[1]) * n[1] + (pos[2] - fc[2]) * n[2]);
            if dist > eps {
                return false;
            }
        }
        true
    }

    /// Locates the cell containing `pos`, searching locally from `hint` via BFS before fallback scan.
    pub fn locate_cell(&self, pos: [f64; 3], hint: usize) -> Option<usize> {
        if hint < self.num_cells() && self.contains_point(hint, pos) {
            return Some(hint);
        }
        if hint < self.num_cells() {
            let mut visited = BTreeSet::new();
            let mut queue = VecDeque::new();
            visited.insert(hint);
            queue.push_back(hint);
            while let Some(c) = queue.pop_front() {
                if self.contains_point(c, pos) {
                    return Some(c);
                }
                if visited.len() > 64 {
                    break;
                }
                for &fid in self.cell_faces(c) {
                    let next = if self.face_owner[fid] == c {
                        self.face_neighbor[fid]
                    } else {
                        Some(self.face_owner[fid])
                    };
                    if let Some(nb) = next
                        && visited.insert(nb)
                    {
                        queue.push_back(nb);
                    }
                }
            }
        }
        (0..self.num_cells()).find(|&c| self.contains_point(c, pos))
    }
}
