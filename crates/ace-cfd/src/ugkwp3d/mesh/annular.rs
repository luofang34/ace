use serde::{Deserialize, Serialize};

use crate::CfdError;

use super::{FaceBoundary3D, UnstructuredMesh3D};

/// Geometric configuration for an unwrapped 2D periodic RDE channel (azimuthal `X`, axial `Y`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct UnwrappedRdeMeshConfig {
    /// Mean circumferential perimeter in metres ($\pi D$).
    pub circumference_m: f64,
    /// Axial combustor + nozzle length in metres.
    pub axial_length_m: f64,
    /// Slab thickness in `Z` in metres.
    pub slab_thickness_m: f64,
    /// Circumferential cell count (`>= 8`).
    pub n_theta: usize,
    /// Axial cell count (`>= 8`).
    pub n_axial: usize,
    /// Injection plenum total pressure in Pa.
    pub plenum_pressure_pa: f64,
    /// Injection plenum total temperature in K.
    pub plenum_temperature_k: f64,
    /// Effective micro-injector open area ratio `(0, 1]`.
    pub injector_area_ratio: f64,
    /// Backpressure at combustor exit in Pa (`None` => supersonic outflow).
    pub outlet_back_pressure_pa: Option<f64>,
}

/// Geometric configuration for an integrated supersonic inlet–isolator–RDE combustor channel.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InletIsolatorRdeMeshConfig {
    /// Axial length of supersonic isolator upstream of RDE injection plane in metres.
    pub isolator_length_m: f64,
    /// Axial length of RDE combustor downstream of injection step in metres.
    pub combustor_length_m: f64,
    /// Channel height (`Y`) in metres.
    pub channel_height_m: f64,
    /// Slab thickness (`Z`) in metres.
    pub slab_thickness_m: f64,
    /// Number of isolator axial cells (`>= 8`).
    pub nx_isolator: usize,
    /// Number of combustor axial cells (`>= 8`).
    pub nx_combustor: usize,
    /// Number of transverse (`Y`) cells (`>= 4`).
    pub ny_cells: usize,
    /// Inlet supersonic inflow condition.
    pub inlet_density: f64,
    /// Inlet supersonic axial velocity in m/s.
    pub inlet_velocity_x: f64,
    /// Inlet static pressure in Pa.
    pub inlet_pressure_pa: f64,
    /// Transverse (`Y`) side wall injector plenum pressure in Pa.
    pub fuel_plenum_pressure_pa: f64,
    /// Fuel injector plenum temperature in K.
    pub fuel_plenum_temperature_k: f64,
    /// Combustor outlet backpressure (`None` => supersonic outflow).
    pub outlet_back_pressure_pa: Option<f64>,
}

/// Geometric configuration for a 3D curved annular RDE sector mesh.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AnnularRdeMeshConfig {
    /// Inner annulus radius $R_i$ in metres.
    pub inner_radius_m: f64,
    /// Outer annulus radius $R_o$ in metres (`> inner_radius_m`).
    pub outer_radius_m: f64,
    /// Axial length in metres (`X` axis).
    pub axial_length_m: f64,
    /// Azimuthal sector sweep angle in radians (`(0, 2*PI]`).
    pub sector_angle_rad: f64,
    /// Axial (`nx`), radial (`nr`), azimuthal (`ntheta`) cell counts.
    pub dims: [usize; 3],
    /// Headwall micro-injector boundary condition (`x = 0`).
    pub headwall_bc: FaceBoundary3D,
    /// Exhaust outlet boundary condition (`x = axial_length_m`).
    pub outlet_bc: FaceBoundary3D,
    /// Annulus wall temperature in K (`None` => adiabatic).
    pub wall_temperature_k: Option<f64>,
}

impl UnstructuredMesh3D {
    /// Builds a 2D periodic unwrapped RDE channel with periodic `X` (azimuthal),
    /// dynamic `ChokedMicroInjector` headwall at `Y = 0`, and outlet at `Y = axial_length_m`.
    pub fn unwrapped_rde_2d(cfg: UnwrappedRdeMeshConfig) -> Result<Self, CfdError> {
        if cfg.n_theta < 4
            || cfg.n_axial < 4
            || cfg.circumference_m <= 0.0
            || cfg.axial_length_m <= 0.0
            || cfg.slab_thickness_m <= 0.0
        {
            return Err(CfdError::Configuration(
                "invalid UnwrappedRdeMeshConfig dimensions".into(),
            ));
        }
        let head = FaceBoundary3D::ChokedMicroInjector {
            plenum_pressure_pa: cfg.plenum_pressure_pa,
            plenum_temperature_k: cfg.plenum_temperature_k,
            area_ratio: cfg.injector_area_ratio,
            injection_species_index: 0,
        };
        let tail = match cfg.outlet_back_pressure_pa {
            Some(p) => FaceBoundary3D::SubsonicPressureOutlet {
                back_pressure_pa: p,
            },
            None => FaceBoundary3D::Outflow,
        };
        let shift = [cfg.circumference_m, 0.0, 0.0];
        let neg_shift = [-cfg.circumference_m, 0.0, 0.0];
        Self::cartesian_box(
            [0.0, 0.0, 0.0],
            [
                cfg.circumference_m,
                cfg.axial_length_m,
                cfg.slab_thickness_m,
            ],
            [cfg.n_theta, cfg.n_axial, 1],
            [
                FaceBoundary3D::Periodic {
                    partner_face: 0,
                    shift,
                },
                FaceBoundary3D::Periodic {
                    partner_face: 0,
                    shift: neg_shift,
                },
                head,
                tail,
                FaceBoundary3D::Symmetry,
                FaceBoundary3D::Symmetry,
            ],
        )
    }

    /// Builds an integrated 2D axial `X` × transverse `Y` inlet–isolator–RDE duct mesh.
    pub fn inlet_isolator_rde_2d(cfg: InletIsolatorRdeMeshConfig) -> Result<Self, CfdError> {
        if cfg.nx_isolator < 4
            || cfg.nx_combustor < 4
            || cfg.ny_cells < 4
            || cfg.isolator_length_m <= 0.0
            || cfg.combustor_length_m <= 0.0
            || cfg.channel_height_m <= 0.0
        {
            return Err(CfdError::Configuration(
                "invalid InletIsolatorRdeMeshConfig dimensions".into(),
            ));
        }
        let nx = cfg.nx_isolator + cfg.nx_combustor;
        let total_len = cfg.isolator_length_m + cfg.combustor_length_m;
        let inlet = FaceBoundary3D::SupersonicInlet {
            density: cfg.inlet_density,
            velocity: [cfg.inlet_velocity_x, 0.0, 0.0],
            pressure: cfg.inlet_pressure_pa,
        };
        let outlet = match cfg.outlet_back_pressure_pa {
            Some(p) => FaceBoundary3D::SubsonicPressureOutlet {
                back_pressure_pa: p,
            },
            None => FaceBoundary3D::Outflow,
        };
        let iso_wall = FaceBoundary3D::AdiabaticWall {
            velocity: [0.0; 3],
            accommodation: 1.0,
        };
        let mut mesh = Self::cartesian_box(
            [0.0, 0.0, 0.0],
            [total_len, cfg.channel_height_m, cfg.slab_thickness_m],
            [nx, cfg.ny_cells, 1],
            [
                inlet,
                outlet,
                iso_wall,
                iso_wall,
                FaceBoundary3D::Symmetry,
                FaceBoundary3D::Symmetry,
            ],
        )?;
        // Upgrade bottom wall faces past the isolator exit into ChokedMicroInjector fuel ports
        let inj_bc = FaceBoundary3D::ChokedMicroInjector {
            plenum_pressure_pa: cfg.fuel_plenum_pressure_pa,
            plenum_temperature_k: cfg.fuel_plenum_temperature_k,
            area_ratio: 0.45,
            injection_species_index: 0,
        };
        let x_step = cfg.isolator_length_m;
        for fid in 0..mesh.num_faces() {
            if mesh.face_boundary[fid].is_wall()
                && mesh.face_normals[fid][1] < -0.5
                && mesh.face_centers[fid][0] >= x_step
            {
                mesh.face_boundary[fid] = inj_bc;
            }
        }
        Ok(mesh)
    }

    /// Builds a body-fitted 3D curved annular RDE sector mesh satisfying GCL to machine precision.
    pub fn annular_rde_3d(cfg: AnnularRdeMeshConfig) -> Result<Self, CfdError> {
        let [nx, nr, nt] = cfg.dims;
        if nx < 2
            || nr < 2
            || nt < 4
            || cfg.inner_radius_m <= 0.0
            || cfg.outer_radius_m <= cfg.inner_radius_m
            || cfg.axial_length_m <= 0.0
            || cfg.sector_angle_rad <= 0.0
            || cfg.sector_angle_rad > 2.0 * core::f64::consts::PI + 1.0e-9
        {
            return Err(CfdError::Configuration(
                "invalid AnnularRdeMeshConfig parameters".into(),
            ));
        }
        let n_cells = nx * nr * nt;
        let v_idx = |i: usize, j: usize, k: usize| (k * (nr + 1) + j) * (nx + 1) + i;
        let idx = |i: usize, j: usize, k: usize| (k * nr + j) * nx + i;
        let dx = cfg.axial_length_m / nx as f64;
        let dr = (cfg.outer_radius_m - cfg.inner_radius_m) / nr as f64;
        let dt = cfg.sector_angle_rad / nt as f64;

        let mut vertices = Vec::with_capacity((nx + 1) * (nr + 1) * (nt + 1));
        for k in 0..=nt {
            let theta = k as f64 * dt;
            let (s, c) = (theta.sin(), theta.cos());
            for j in 0..=nr {
                let r = cfg.inner_radius_m + j as f64 * dr;
                for i in 0..=nx {
                    vertices.push([i as f64 * dx, r * c, r * s]);
                }
            }
        }

        let mut cell_centers = Vec::with_capacity(n_cells);
        let mut cell_volumes = Vec::with_capacity(n_cells);
        let mut cell_min_bounds = Vec::with_capacity(n_cells);
        let mut cell_max_bounds = Vec::with_capacity(n_cells);
        let mut cell_hex_vertices = Vec::with_capacity(n_cells);

        for k in 0..nt {
            for j in 0..nr {
                for i in 0..nx {
                    let h = [
                        v_idx(i, j, k),
                        v_idx(i + 1, j, k),
                        v_idx(i + 1, j + 1, k),
                        v_idx(i, j + 1, k),
                        v_idx(i, j, k + 1),
                        v_idx(i + 1, j, k + 1),
                        v_idx(i + 1, j + 1, k + 1),
                        v_idx(i, j + 1, k + 1),
                    ];
                    let (cen, vol, bmin, bmax) = hex_geometry(&vertices, h);
                    cell_centers.push(cen);
                    cell_volumes.push(vol);
                    cell_min_bounds.push(bmin);
                    cell_max_bounds.push(bmax);
                    cell_hex_vertices.push(h);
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
        populate_annular_faces(&mut mesh, &cfg, idx);
        mesh.rebuild_cell_faces_csr();
        mesh.compute_graph_coloring();
        Ok(mesh)
    }
}

fn populate_annular_faces(
    mesh: &mut UnstructuredMesh3D,
    cfg: &AnnularRdeMeshConfig,
    idx: impl Fn(usize, usize, usize) -> usize,
) {
    let [nx, nr, nt] = cfg.dims;
    let wall_bc = match cfg.wall_temperature_k {
        Some(t) => FaceBoundary3D::IsothermalWall {
            temperature_k: t,
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
        None => FaceBoundary3D::AdiabaticWall {
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
    };
    let periodic_full = (cfg.sector_angle_rad - 2.0 * core::f64::consts::PI).abs() < 1.0e-6;
    let v_idx = |i: usize, j: usize, k: usize| (k * (nr + 1) + j) * (nx + 1) + i;

    for k in 0..nt {
        for j in 0..nr {
            for i in 0..=nx {
                let q = [
                    v_idx(i, j, k),
                    v_idx(i, j + 1, k),
                    v_idx(i, j + 1, k + 1),
                    v_idx(i, j, k + 1),
                ];
                let (c, n, a) = quad_geometry(&mesh.vertices, q);
                let (owner, nb, bc, n_out) = if i == 0 {
                    (idx(0, j, k), None, cfg.headwall_bc, [-n[0], -n[1], -n[2]])
                } else if i == nx {
                    (idx(nx - 1, j, k), None, cfg.outlet_bc, n)
                } else {
                    (
                        idx(i - 1, j, k),
                        Some(idx(i, j, k)),
                        FaceBoundary3D::Interior,
                        n,
                    )
                };
                mesh.push_face(owner, nb, bc, c, n_out, a);
            }
        }
    }
    for k in 0..nt {
        for j in 0..=nr {
            for i in 0..nx {
                let q = [
                    v_idx(i, j, k),
                    v_idx(i, j, k + 1),
                    v_idx(i + 1, j, k + 1),
                    v_idx(i + 1, j, k),
                ];
                let (c, n, a) = quad_geometry(&mesh.vertices, q);
                let (owner, nb, bc, n_out) = if j == 0 {
                    (idx(i, 0, k), None, wall_bc, [-n[0], -n[1], -n[2]])
                } else if j == nr {
                    (idx(i, nr - 1, k), None, wall_bc, n)
                } else {
                    (
                        idx(i, j - 1, k),
                        Some(idx(i, j, k)),
                        FaceBoundary3D::Interior,
                        n,
                    )
                };
                mesh.push_face(owner, nb, bc, c, n_out, a);
            }
        }
    }
    for k in 0..nt {
        for j in 0..nr {
            for i in 0..nx {
                let q = [
                    v_idx(i, j, k),
                    v_idx(i + 1, j, k),
                    v_idx(i + 1, j + 1, k),
                    v_idx(i, j + 1, k),
                ];
                let (c, n, a) = quad_geometry(&mesh.vertices, q);
                if k == 0 && !periodic_full {
                    mesh.push_face(
                        idx(i, j, 0),
                        None,
                        FaceBoundary3D::Symmetry,
                        c,
                        [-n[0], -n[1], -n[2]],
                        a,
                    );
                } else if k > 0 {
                    mesh.push_face(
                        idx(i, j, k - 1),
                        Some(idx(i, j, k)),
                        FaceBoundary3D::Interior,
                        c,
                        n,
                        a,
                    );
                }
            }
        }
    }
    if periodic_full {
        for j in 0..nr {
            for i in 0..nx {
                let q = [
                    v_idx(i, j, nt),
                    v_idx(i + 1, j, nt),
                    v_idx(i + 1, j + 1, nt),
                    v_idx(i, j + 1, nt),
                ];
                let (c, n, a) = quad_geometry(&mesh.vertices, q);
                mesh.push_face(
                    idx(i, j, nt - 1),
                    Some(idx(i, j, 0)),
                    FaceBoundary3D::Interior,
                    c,
                    n,
                    a,
                );
            }
        }
    } else {
        for j in 0..nr {
            for i in 0..nx {
                let q = [
                    v_idx(i, j, nt),
                    v_idx(i + 1, j, nt),
                    v_idx(i + 1, j + 1, nt),
                    v_idx(i, j + 1, nt),
                ];
                let (c, n, a) = quad_geometry(&mesh.vertices, q);
                mesh.push_face(idx(i, j, nt - 1), None, FaceBoundary3D::Symmetry, c, n, a);
            }
        }
    }
}

fn quad_geometry(verts: &[[f64; 3]], q: [usize; 4]) -> ([f64; 3], [f64; 3], f64) {
    let p0 = verts[q[0]];
    let p1 = verts[q[1]];
    let p2 = verts[q[2]];
    let p3 = verts[q[3]];
    let center = [
        0.25 * (p0[0] + p1[0] + p2[0] + p3[0]),
        0.25 * (p0[1] + p1[1] + p2[1] + p3[1]),
        0.25 * (p0[2] + p1[2] + p2[2] + p3[2]),
    ];
    let d1 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let d2 = [p3[0] - p1[0], p3[1] - p1[1], p3[2] - p1[2]];
    let cr = [
        0.5 * (d1[1] * d2[2] - d1[2] * d2[1]),
        0.5 * (d1[2] * d2[0] - d1[0] * d2[2]),
        0.5 * (d1[0] * d2[1] - d1[1] * d2[0]),
    ];
    let area = (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2])
        .sqrt()
        .max(1.0e-30);
    (center, [cr[0] / area, cr[1] / area, cr[2] / area], area)
}

fn hex_geometry(verts: &[[f64; 3]], h: [usize; 8]) -> ([f64; 3], f64, [f64; 3], [f64; 3]) {
    let mut center = [0.0; 3];
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for &vid in &h {
        let p = verts[vid];
        for d in 0..3 {
            center[d] += 0.125 * p[d];
            bmin[d] = bmin[d].min(p[d]);
            bmax[d] = bmax[d].max(p[d]);
        }
    }
    let quads = [
        [h[0], h[3], h[2], h[1]],
        [h[4], h[5], h[6], h[7]],
        [h[0], h[1], h[5], h[4]],
        [h[1], h[2], h[6], h[5]],
        [h[2], h[3], h[7], h[6]],
        [h[3], h[0], h[4], h[7]],
    ];
    let mut vol3 = 0.0;
    for q in quads {
        let (fc, fnm, fa) = quad_geometry(verts, q);
        let h_pyr = ((fc[0] - center[0]) * fnm[0]
            + (fc[1] - center[1]) * fnm[1]
            + (fc[2] - center[2]) * fnm[2])
            .abs();
        vol3 += h_pyr * fa;
    }
    (center, (vol3 / 3.0).abs().max(1.0e-30), bmin, bmax)
}
