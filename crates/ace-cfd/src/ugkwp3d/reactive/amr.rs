use std::collections::{BTreeMap, BTreeSet};

use crate::CfdError;

use super::super::octree::{
    AmrAdaptReport, CellKey, SolutionAmrConfig, assemble_octree_mesh, enforce_two_to_one_balance,
};
use super::solver::ReactiveDetonationSolver;
use super::thermo::{MAX_REACTIVE_SPECIES, ReactiveConserved};

impl ReactiveDetonationSolver {
    /// Adapts a multi-species reactive octree mesh conservatively using heat release,
    /// species mass-fraction gradients, density/pressure gradients, and shock sensors.
    pub fn adapt_octree_reactive(
        &mut self,
        criteria: &SolutionAmrConfig,
    ) -> Result<AmrAdaptReport, CfdError> {
        let meta = self.mesh.octree.clone().ok_or_else(|| {
            CfdError::Configuration(
                "adapt_octree_reactive requires an octree mesh from build_octree_mesh*".into(),
            )
        })?;
        if criteria.max_level > 6 || criteria.min_level > criteria.max_level {
            return Err(CfdError::Configuration(
                "invalid SolutionAmrConfig level bounds".into(),
            ));
        }

        let prims = self.primitives()?;
        let old_n = self.mesh.num_cells();
        let mass_before: f64 = self
            .state
            .iter()
            .enumerate()
            .map(|(c, u)| u.mass * self.mesh.cell_volumes[c])
            .sum();

        let q_ref = self
            .heat_release
            .iter()
            .map(|q| q.abs())
            .fold(1.0e6_f64, f64::max);
        let mut indicators = vec![0.0_f64; old_n];
        for c in 0..old_n {
            let p_c = prims[c];
            let mut max_dp = 0.0_f64;
            let mut max_dr = 0.0_f64;
            let mut max_dy = 0.0_f64;
            for &fid in self.mesh.cell_faces(c) {
                if let Some(nb) = self.mesh.face_neighbor[fid] {
                    let other = if nb == c {
                        self.mesh.face_owner[fid]
                    } else {
                        nb
                    };
                    let p_n = prims[other];
                    max_dp =
                        max_dp.max((p_n.pressure - p_c.pressure).abs() / p_c.pressure.max(1.0));
                    max_dr =
                        max_dr.max((p_n.density - p_c.density).abs() / p_c.density.max(1.0e-9));
                    for sp in 0..self.mixture.num_species {
                        max_dy =
                            max_dy.max((p_n.mass_fractions[sp] - p_c.mass_fractions[sp]).abs());
                    }
                }
            }
            let ind_q = criteria.heat_release_weight * (self.heat_release[c].abs() / q_ref);
            let ind_y = criteria.species_grad_weight * max_dy;
            let ind_p = criteria.pressure_grad_weight * max_dp;
            let ind_r = criteria.density_grad_weight * max_dr;
            let ind_s = criteria.shock_weight * (max_dp / (0.2 + max_dp));
            indicators[c] = ind_q + ind_y + ind_p + ind_r + ind_s;
        }
        let max_indicator = indicators.iter().copied().fold(0.0_f64, f64::max);

        let mut leaf_set: BTreeSet<CellKey> = meta.cell_keys.iter().copied().collect();
        let mut key_to_old: BTreeMap<CellKey, usize> = meta
            .cell_keys
            .iter()
            .copied()
            .enumerate()
            .map(|(i, k)| (k, i))
            .collect();

        let mut order: Vec<usize> = (0..old_n).collect();
        order.sort_by(|&a, &b| indicators[b].total_cmp(&indicators[a]));
        let mut refined = 0usize;
        for c in order {
            if leaf_set.len() >= criteria.max_cells {
                break;
            }
            let key = meta.cell_keys[c];
            if key.level < criteria.max_level && indicators[c] >= criteria.refine_threshold {
                leaf_set.remove(&key);
                for ch in key.children(meta.config.z_slab_2d) {
                    leaf_set.insert(ch);
                }
                refined = refined.wrapping_add(1);
            }
        }

        let coarsened = coarsen_inactive(&meta, &indicators, criteria, &mut leaf_set);
        let mut balanced: BTreeMap<CellKey, ()> = leaf_set.into_iter().map(|k| (k, ())).collect();
        enforce_two_to_one_balance(meta.config, &mut balanced);
        let new_mesh = assemble_octree_mesh(meta.config, meta.outer_bcs, &balanced, None);
        let new_keys = new_mesh
            .octree
            .as_ref()
            .map(|m| m.cell_keys.clone())
            .unwrap_or_default();

        // Strictly conservative restriction / uniform child prolongation
        let mut new_state = Vec::with_capacity(new_keys.len());
        let mut new_q = Vec::with_capacity(new_keys.len());
        let split_stride = if meta.config.z_slab_2d { 4.0 } else { 8.0 };
        for key in &new_keys {
            if let Some(&old_id) = key_to_old.get(key) {
                new_state.push(self.state[old_id]);
                new_q.push(self.heat_release[old_id]);
                continue;
            }
            // Check if this key is an ancestor (coarsened)
            let descendants: Vec<usize> = meta
                .cell_keys
                .iter()
                .enumerate()
                .filter(|&(_, k)| is_descendant(k, key))
                .map(|(id, _)| id)
                .collect();
            if !descendants.is_empty() {
                let mut acc = ReactiveConserved::ZERO;
                let mut vol_sum = 0.0;
                let mut q_acc = 0.0;
                for &d in &descendants {
                    let v = self.mesh.cell_volumes[d];
                    acc.add_scaled(&self.state[d], v);
                    q_acc += self.heat_release[d] * v;
                    vol_sum += v;
                }
                let inv_v = 1.0 / vol_sum.max(1.0e-30);
                let mut avg = ReactiveConserved::ZERO;
                avg.add_scaled(&acc, inv_v);
                new_state.push(avg);
                new_q.push(q_acc * inv_v);
            } else {
                // Find ancestor in old mesh
                let mut cur = *key;
                let mut found = 0usize;
                while cur.level > 0 {
                    cur = CellKey {
                        level: cur.level - 1,
                        ix: cur.ix / 2,
                        iy: cur.iy / 2,
                        iz: if meta.config.z_slab_2d {
                            cur.iz
                        } else {
                            cur.iz / 2
                        },
                    };
                    if let Some(&id) = key_to_old.get(&cur) {
                        found = id;
                        break;
                    }
                }
                let _ = split_stride;
                new_state.push(self.state[found]);
                new_q.push(self.heat_release[found]);
            }
        }
        let _ = &mut key_to_old;
        let mass_after: f64 = new_state
            .iter()
            .enumerate()
            .map(|(c, u)| u.mass * new_mesh.cell_volumes[c])
            .sum();

        self.mesh = new_mesh;
        self.state = new_state;
        self.heat_release = new_q;
        let _ = MAX_REACTIVE_SPECIES;

        Ok(AmrAdaptReport {
            cells_before: old_n,
            cells_after: self.mesh.num_cells(),
            cells_refined: refined,
            cells_coarsened: coarsened,
            max_indicator,
            mass_before_kg: mass_before,
            mass_after_kg: mass_after,
        })
    }
}

fn is_descendant(child: &CellKey, parent: &CellKey) -> bool {
    if child.level <= parent.level {
        return false;
    }
    let dl = child.level - parent.level;
    (child.ix >> dl) == parent.ix && (child.iy >> dl) == parent.iy
}

fn coarsen_inactive(
    meta: &super::super::octree::OctreeMeta,
    indicators: &[f64],
    criteria: &SolutionAmrConfig,
    leaf_set: &mut BTreeSet<CellKey>,
) -> usize {
    let mut coarsened = 0usize;
    let key_ind: BTreeMap<CellKey, f64> = meta
        .cell_keys
        .iter()
        .copied()
        .enumerate()
        .map(|(i, k)| (k, indicators[i]))
        .collect();
    let parents: BTreeSet<CellKey> = leaf_set
        .iter()
        .filter(|k| k.level > criteria.min_level)
        .map(|k| CellKey {
            level: k.level - 1,
            ix: k.ix / 2,
            iy: k.iy / 2,
            iz: if meta.config.z_slab_2d {
                k.iz
            } else {
                k.iz / 2
            },
        })
        .collect();
    for p in parents {
        let sibs = p.children(meta.config.z_slab_2d);
        if sibs.iter().all(|s| {
            leaf_set.contains(s)
                && key_ind
                    .get(s)
                    .is_some_and(|&v| v < criteria.coarsen_threshold)
        }) {
            for s in sibs {
                leaf_set.remove(&s);
            }
            leaf_set.insert(p);
            coarsened = coarsened.wrapping_add(1);
        }
    }
    coarsened
}
