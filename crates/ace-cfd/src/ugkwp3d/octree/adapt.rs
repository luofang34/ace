//! Solution-adaptive conservative 2:1 balanced octree refinement and coarsening.

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;

use crate::CfdError;

use super::super::mesh::UnstructuredMesh3D;
use super::super::particles_3d::Particle3D;
use super::super::reconstruct::Reconstruction3D;
use super::super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};
use super::super::turbulence::SaTurbulence3D;
use super::{BodySdf3D, CellKey, assemble_octree_mesh, enforce_two_to_one_balance};

mod transfer;
use transfer::{remap_particles, transfer_fields};

/// Multi-criterion indicator weights and budget limits for dynamic octree adaptation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolutionAmrConfig {
    /// Minimum allowed octree level when coarsening (`0..=max_level`).
    pub min_level: u8,
    /// Maximum allowed octree level when refining (`<= 6`).
    pub max_level: u8,
    /// Dimensionless indicator threshold above which a cell is queued for splitting.
    pub refine_threshold: f64,
    /// Dimensionless indicator threshold below which complete sibling families may coarsen.
    pub coarsen_threshold: f64,
    /// Maximum total cell budget allowed after adaptation.
    pub max_cells: usize,
    /// Weight on normalized vorticity magnitude $|\boldsymbol{\omega}| h / u_{\text{ref}}$.
    pub vorticity_weight: f64,
    /// Weight on normalized Q-criterion vortex core strength $\sqrt{\max(0, 2Q)}\, h / u_{\text{ref}}$.
    pub q_criterion_weight: f64,
    /// Weight on normalized density gradient $\|\nabla\rho\| h / \rho$.
    pub density_grad_weight: f64,
    /// Weight on relative neighbor pressure variation $\max |\Delta p| / p$.
    pub pressure_grad_weight: f64,
    /// Weight on continuous Mach-pressure shock sensor.
    pub shock_weight: f64,
    /// Weight on normalized chemical heat-release rate (reactive detonation fronts).
    pub heat_release_weight: f64,
    /// Weight on species mass-fraction gradients (flame/detonation/contact fronts).
    pub species_grad_weight: f64,
    /// Protect the geometry refinement band around immersed bodies from coarsening.
    pub protect_body_band: bool,
}

impl Default for SolutionAmrConfig {
    fn default() -> Self {
        Self {
            min_level: 0,
            max_level: 4,
            refine_threshold: 0.15,
            coarsen_threshold: 0.03,
            max_cells: 50_000,
            vorticity_weight: 1.0,
            q_criterion_weight: 1.0,
            density_grad_weight: 1.0,
            pressure_grad_weight: 0.5,
            shock_weight: 1.0,
            heat_release_weight: 0.0,
            species_grad_weight: 0.0,
            protect_body_band: true,
        }
    }
}

/// Summary statistics returned by [`crate::ugkwp3d::Ugkwp3DSolver::adapt_octree`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmrAdaptReport {
    /// Total cells before adaptation.
    pub cells_before: usize,
    /// Total cells after adaptation (including 2:1 balance propagation).
    pub cells_after: usize,
    /// Number of fluid cells explicitly split by solution indicators.
    pub cells_refined: usize,
    /// Number of complete sibling families coarsened into parent cells.
    pub cells_coarsened: usize,
    /// Peak solution adaptation indicator observed across fluid cells.
    pub max_indicator: f64,
    /// Total fluid mass in kg before field transfer.
    pub mass_before_kg: f64,
    /// Total fluid mass in kg after conservative prolongation/restriction.
    pub mass_after_kg: f64,
}

pub(crate) struct AdaptedState {
    pub mesh: UnstructuredMesh3D,
    pub macros: Vec<Conserved3D>,
    pub macros_prev: Vec<Conserved3D>,
    pub wave: Vec<Conserved3D>,
    pub nu_tilde: Vec<f64>,
    pub report: AmrAdaptReport,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn adapt_octree_state(
    old_mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    freestream: Primitive3D,
    prims: &[Primitive3D],
    macros: &[Conserved3D],
    macros_prev: &[Conserved3D],
    wave: &[Conserved3D],
    nu_tilde: &[f64],
    rec: &Reconstruction3D,
    particles: &mut [Particle3D],
    criteria: &SolutionAmrConfig,
    body_opt: Option<(&dyn BodySdf3D, f64)>,
) -> Result<AdaptedState, CfdError> {
    let meta = old_mesh.octree.as_ref().ok_or_else(|| {
        CfdError::Configuration(
            "adapt_octree requires a mesh created by build_octree_mesh or build_octree_mesh_unbounded"
                .into(),
        )
    })?;
    if criteria.max_level > 6 || criteria.min_level > criteria.max_level {
        return Err(CfdError::Configuration(
            "invalid SolutionAmrConfig level bounds (require min_level <= max_level <= 6)".into(),
        ));
    }
    if criteria.coarsen_threshold >= criteria.refine_threshold {
        return Err(CfdError::Configuration(
            "SolutionAmrConfig coarsen_threshold must be strictly less than refine_threshold"
                .into(),
        ));
    }

    let config = meta.config;
    let old_keys = &meta.cell_keys;
    let n_old = old_mesh.num_cells();
    let mass_before_kg = fluid_mass(old_mesh, macros);

    let indicators = compute_cell_indicators(old_mesh, gas, freestream, prims, rec, criteria);
    let max_indicator = indicators.iter().copied().fold(0.0_f64, f64::max);

    let protected = compute_protected_mask(old_mesh, &config, old_keys, criteria, body_opt);
    let (mut next_leaves, cells_refined, cells_coarsened) = select_adapted_leaves(
        old_mesh,
        &config,
        old_keys,
        &indicators,
        &protected,
        criteria,
    );

    enforce_two_to_one_balance(config, &mut next_leaves);

    let new_mesh = assemble_octree_mesh(config, meta.outer_bcs, &next_leaves, body_opt);
    let n_new = new_mesh.num_cells();
    let new_meta = new_mesh
        .octree
        .as_ref()
        .ok_or_else(|| CfdError::Configuration("assembled octree mesh missing metadata".into()))?;

    let (new_macros, new_macros_prev, new_wave, new_nu) = transfer_fields(
        old_mesh,
        &new_mesh,
        old_keys,
        &new_meta.cell_keys,
        gas,
        macros,
        macros_prev,
        wave,
        nu_tilde,
        rec,
        config.z_slab_2d,
    );

    remap_particles(particles, &next_leaves, &new_meta.cell_keys, config);

    let mass_after_kg = fluid_mass(&new_mesh, &new_macros);
    Ok(AdaptedState {
        mesh: new_mesh,
        macros: new_macros,
        macros_prev: new_macros_prev,
        wave: new_wave,
        nu_tilde: new_nu,
        report: AmrAdaptReport {
            cells_before: n_old,
            cells_after: n_new,
            cells_refined,
            cells_coarsened,
            max_indicator,
            mass_before_kg,
            mass_after_kg,
        },
    })
}

fn compute_cell_indicators(
    mesh: &UnstructuredMesh3D,
    gas: PlanetaryGas,
    freestream: Primitive3D,
    prims: &[Primitive3D],
    rec: &Reconstruction3D,
    criteria: &SolutionAmrConfig,
) -> Vec<f64> {
    let fs_spd = (freestream.velocity[0].powi(2)
        + freestream.velocity[1].powi(2)
        + freestream.velocity[2].powi(2))
    .sqrt();
    let u_ref = fs_spd.max(0.05 * gas.sound_speed(freestream)).max(1.0e-6);

    (0..mesh.num_cells())
        .into_par_iter()
        .map(|c| {
            if mesh.cell_is_solid[c] {
                return 0.0;
            }
            let h = mesh.cell_size(c);
            let p = prims[c];
            let vg = SaTurbulence3D::velocity_gradients(rec, prims, c);

            let ox = vg[2][1] - vg[1][2];
            let oy = vg[0][2] - vg[2][0];
            let oz = vg[1][0] - vg[0][1];
            let omega_mag = (ox * ox + oy * oy + oz * oz).sqrt();
            let eta_vort = omega_mag * h / u_ref;

            let mut rot_sq = 0.0_f64;
            let mut strain_sq = 0.0_f64;
            for i in 0..3 {
                for j in 0..3 {
                    let s_ij = 0.5 * (vg[i][j] + vg[j][i]);
                    let w_ij = 0.5 * (vg[i][j] - vg[j][i]);
                    strain_sq += s_ij * s_ij;
                    rot_sq += w_ij * w_ij;
                }
            }
            let q_val = 0.5 * (rot_sq - strain_sq);
            let eta_q = (2.0 * q_val).max(0.0).sqrt() * h / u_ref;

            let grho = &rec.gradients[c][0];
            let grad_rho_mag = (grho[0] * grho[0] + grho[1] * grho[1] + grho[2] * grho[2]).sqrt();
            let eta_rho = grad_rho_mag * h / p.density.max(1.0e-30);

            let mut max_dp_rel = 0.0_f64;
            for &fid in mesh.cell_faces(c) {
                let nb = if mesh.face_owner[fid] == c {
                    mesh.face_neighbor[fid]
                } else {
                    Some(mesh.face_owner[fid])
                };
                if let Some(nb_id) = nb
                    && !mesh.cell_is_solid[nb_id]
                {
                    let dp = (prims[nb_id].pressure - p.pressure).abs() / p.pressure.max(1.0e-30);
                    max_dp_rel = max_dp_rel.max(dp);
                }
            }

            (criteria.vorticity_weight * eta_vort)
                .max(criteria.q_criterion_weight * eta_q)
                .max(criteria.density_grad_weight * eta_rho)
                .max(criteria.pressure_grad_weight * max_dp_rel)
                .max(criteria.shock_weight * rec.shock_sensor[c])
        })
        .collect()
}

fn compute_protected_mask(
    mesh: &UnstructuredMesh3D,
    config: &super::OctreeAmrConfig,
    keys: &[CellKey],
    criteria: &SolutionAmrConfig,
    body_opt: Option<(&dyn BodySdf3D, f64)>,
) -> Vec<bool> {
    if !criteria.protect_body_band {
        return vec![false; keys.len()];
    }
    let Some((body, time_s)) = body_opt else {
        return vec![false; keys.len()];
    };
    keys.iter()
        .enumerate()
        .map(|(c, &key)| {
            if mesh.cell_is_solid[c] {
                return true;
            }
            let (min, max) = key.bounds(*config);
            let diag =
                ((max[0] - min[0]).powi(2) + (max[1] - min[1]).powi(2) + (max[2] - min[2]).powi(2))
                    .sqrt();
            body.signed_distance(mesh.cell_centers[c], time_s).abs()
                <= config.refine_band_factor * diag
        })
        .collect()
}

fn select_adapted_leaves(
    mesh: &UnstructuredMesh3D,
    config: &super::OctreeAmrConfig,
    old_keys: &[CellKey],
    indicators: &[f64],
    protected: &[bool],
    criteria: &SolutionAmrConfig,
) -> (BTreeMap<CellKey, ()>, usize, usize) {
    let mut leaves: BTreeMap<CellKey, ()> = old_keys.iter().map(|&k| (k, ())).collect();
    let old_key_to_id: BTreeMap<CellKey, usize> =
        old_keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();

    let mut refine_candidates: Vec<(f64, usize, CellKey)> = old_keys
        .iter()
        .enumerate()
        .filter(|&(c, &k)| {
            !mesh.cell_is_solid[c]
                && k.level < criteria.max_level
                && indicators[c] >= criteria.refine_threshold
        })
        .map(|(c, &k)| (indicators[c], c, k))
        .collect();
    refine_candidates.sort_by(|a, b| b.0.total_cmp(&a.0));

    let split_net = if config.z_slab_2d { 3usize } else { 7usize };
    let mut estimated_cells = old_keys.len();
    let mut refined_keys = BTreeSet::new();
    let mut cells_refined = 0usize;
    for (_, _, key) in refine_candidates {
        if estimated_cells + split_net > criteria.max_cells {
            break;
        }
        if leaves.remove(&key).is_some() {
            for ch in key.children(config.z_slab_2d) {
                leaves.insert(ch, ());
            }
            refined_keys.insert(key);
            estimated_cells += split_net;
            cells_refined = cells_refined.wrapping_add(1);
        }
    }

    let mut parent_groups: BTreeMap<CellKey, Vec<usize>> = BTreeMap::new();
    for (cid, &k) in old_keys.iter().enumerate() {
        if k.level <= criteria.min_level || refined_keys.contains(&k) {
            continue;
        }
        if let Some(parent) = k.parent(config.z_slab_2d) {
            parent_groups.entry(parent).or_default().push(cid);
        }
    }
    let family_size = if config.z_slab_2d { 4usize } else { 8usize };
    let mut cells_coarsened = 0usize;
    for (parent, member_ids) in parent_groups {
        if member_ids.len() != family_size {
            continue;
        }
        let all_quiescent = member_ids.iter().all(|&cid| {
            let k = old_keys[cid];
            leaves.contains_key(&k)
                && !mesh.cell_is_solid[cid]
                && !protected[cid]
                && indicators[cid] < criteria.coarsen_threshold
        });
        if !all_quiescent {
            continue;
        }
        let expected = parent.children(config.z_slab_2d);
        if expected.iter().all(|ch| old_key_to_id.contains_key(ch)) {
            for ch in expected {
                leaves.remove(&ch);
            }
            leaves.insert(parent, ());
            cells_coarsened = cells_coarsened.wrapping_add(1);
        }
    }

    (leaves, cells_refined, cells_coarsened)
}

fn fluid_mass(mesh: &UnstructuredMesh3D, macros: &[Conserved3D]) -> f64 {
    (0..mesh.num_cells())
        .filter(|&c| !mesh.cell_is_solid[c])
        .map(|c| macros[c][0] * mesh.cell_volumes[c])
        .sum()
}
