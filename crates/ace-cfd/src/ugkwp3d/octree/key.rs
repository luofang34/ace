use crate::ugkwp3d::mesh::FaceBoundary3D;

use super::OctreeAmrConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CellKey {
    pub level: u8,
    pub ix: usize,
    pub iy: usize,
    pub iz: usize,
}

/// Persistent octree metadata enabling solution-adaptive mesh refinement and conservative prolongation.
#[derive(Debug, Clone)]
pub(crate) struct OctreeMeta {
    pub config: OctreeAmrConfig,
    pub outer_bcs: [FaceBoundary3D; 6],
    pub cell_keys: Vec<CellKey>,
}

impl CellKey {
    pub(crate) fn dims(config: OctreeAmrConfig, level: u8) -> [usize; 3] {
        let s = 1usize << level;
        let nz = if config.z_slab_2d {
            config.root_dims[2]
        } else {
            config.root_dims[2] * s
        };
        [config.root_dims[0] * s, config.root_dims[1] * s, nz]
    }

    pub(crate) fn bounds(self, config: OctreeAmrConfig) -> ([f64; 3], [f64; 3]) {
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

    pub(crate) fn center(self, config: OctreeAmrConfig) -> [f64; 3] {
        let (min, max) = self.bounds(config);
        [
            0.5 * (min[0] + max[0]),
            0.5 * (min[1] + max[1]),
            0.5 * (min[2] + max[2]),
        ]
    }

    pub(crate) fn parent(self, z_slab_2d: bool) -> Option<Self> {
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

    pub(crate) fn children(self, z_slab_2d: bool) -> Vec<Self> {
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

    /// Locates the `CellKey` at `level` containing physical coordinate `pos`.
    pub(crate) fn locate_at_level(
        config: OctreeAmrConfig,
        level: u8,
        pos: [f64; 3],
    ) -> Option<Self> {
        let dims = Self::dims(config, level);
        let mut idx = [0usize; 3];
        for axis in 0..3 {
            let span = config.bounds_max[axis] - config.bounds_min[axis];
            if span <= 0.0 || !pos[axis].is_finite() {
                return None;
            }
            let norm = (pos[axis] - config.bounds_min[axis]) / span;
            if !(-1.0e-9..=1.0 + 1.0e-9).contains(&norm) {
                return None;
            }
            let scaled = (norm.clamp(0.0, 1.0 - 1.0e-12) * dims[axis] as f64).floor() as usize;
            idx[axis] = scaled.min(dims[axis] - 1);
        }
        Some(Self {
            level,
            ix: idx[0],
            iy: idx[1],
            iz: idx[2],
        })
    }
}
