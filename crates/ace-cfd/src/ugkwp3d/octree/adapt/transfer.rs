use std::collections::BTreeMap;

use super::super::{OctreeAmrConfig, find_containing_leaf};
use super::CellKey;
use crate::ugkwp3d::mesh::UnstructuredMesh3D;
use crate::ugkwp3d::particles_3d::Particle3D;
use crate::ugkwp3d::reconstruct::Reconstruction3D;
use crate::ugkwp3d::thermo::{Conserved3D, PlanetaryGas};

#[allow(clippy::too_many_arguments)]
pub(super) fn transfer_fields(
    old_mesh: &UnstructuredMesh3D,
    new_mesh: &UnstructuredMesh3D,
    old_keys: &[CellKey],
    new_keys: &[CellKey],
    gas: PlanetaryGas,
    macros: &[Conserved3D],
    macros_prev: &[Conserved3D],
    wave: &[Conserved3D],
    nu_tilde: &[f64],
    rec: &Reconstruction3D,
    z_slab_2d: bool,
) -> (
    Vec<Conserved3D>,
    Vec<Conserved3D>,
    Vec<Conserved3D>,
    Vec<f64>,
) {
    let n_new = new_keys.len();
    let old_map: BTreeMap<CellKey, usize> =
        old_keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
    let new_map: BTreeMap<CellKey, usize> =
        new_keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();

    let mut w_sum = vec![[0.0_f64; 6]; n_new];
    let mut wp_sum = vec![[0.0_f64; 6]; n_new];
    let mut wv_sum = vec![[0.0_f64; 6]; n_new];
    let mut nu_sum = vec![0.0_f64; n_new];
    let mut vol_acc = vec![0.0_f64; n_new];

    // Pass 1: exact matches (level ==) and coarsened cells (new_key strictly coarser than old_key).
    for (old_c, &ok) in old_keys.iter().enumerate() {
        let mut cur = Some(ok);
        while let Some(k) = cur {
            if let Some(&new_c) = new_map.get(&k) {
                let ov = old_mesh.cell_volumes[old_c];
                for m in 0..6 {
                    w_sum[new_c][m] += ov * macros[old_c][m];
                    wp_sum[new_c][m] += ov * macros_prev[old_c][m];
                    wv_sum[new_c][m] += ov * wave[old_c][m];
                }
                nu_sum[new_c] += ov * nu_tilde[old_c];
                vol_acc[new_c] += ov;
                break;
            }
            cur = k.parent(z_slab_2d);
        }
    }

    let mut out_w = vec![[0.0_f64; 6]; n_new];
    let mut out_wp = vec![[0.0_f64; 6]; n_new];
    let mut out_wv = vec![[0.0_f64; 6]; n_new];
    let mut out_nu = vec![0.0_f64; n_new];
    let mut fine_groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();

    for new_c in 0..n_new {
        if vol_acc[new_c] > 0.0 {
            let inv_v = 1.0 / vol_acc[new_c];
            for m in 0..6 {
                out_w[new_c][m] = w_sum[new_c][m] * inv_v;
                out_wp[new_c][m] = wp_sum[new_c][m] * inv_v;
                out_wv[new_c][m] = wv_sum[new_c][m] * inv_v;
            }
            out_nu[new_c] = (nu_sum[new_c] * inv_v).max(0.0);
        } else {
            // Pass 2 setup: new_c is strictly finer than some old ancestor leaf.
            let mut cur = new_keys[new_c].parent(z_slab_2d);
            while let Some(k) = cur {
                if let Some(&old_anc) = old_map.get(&k) {
                    fine_groups.entry(old_anc).or_default().push(new_c);
                    break;
                }
                cur = k.parent(z_slab_2d);
            }
        }
    }

    // Pass 2: strictly conservative limited-linear prolongation onto refined child families.
    for (old_anc, children) in fine_groups {
        let xc_old = old_mesh.cell_centers[old_anc];
        let mut linear_ok = !old_mesh.cell_is_solid[old_anc];
        let mut cand_w = Vec::with_capacity(children.len());
        let mut cand_wp = Vec::with_capacity(children.len());
        let mut cand_wv = Vec::with_capacity(children.len());

        for &new_c in &children {
            let xc_new = new_mesh.cell_centers[new_c];
            let d = [
                xc_new[0] - xc_old[0],
                xc_new[1] - xc_old[1],
                xc_new[2] - xc_old[2],
            ];
            let w_lin: Conserved3D = std::array::from_fn(|m| {
                let lim = rec.limiters[old_anc][m];
                let g = rec.gradients[old_anc][m];
                macros[old_anc][m] + lim * (g[0] * d[0] + g[1] * d[1] + g[2] * d[2])
            });
            let wp_lin: Conserved3D = std::array::from_fn(|m| {
                let lim = rec.limiters[old_anc][m];
                let g = rec.gradients[old_anc][m];
                macros_prev[old_anc][m] + lim * (g[0] * d[0] + g[1] * d[1] + g[2] * d[2])
            });
            let wv_lin: Conserved3D = std::array::from_fn(|m| {
                let lim = rec.limiters[old_anc][m];
                let g = rec.gradients[old_anc][m];
                wave[old_anc][m] + lim * (g[0] * d[0] + g[1] * d[1] + g[2] * d[2])
            });
            if gas.primitive(w_lin, new_c).is_err() {
                linear_ok = false;
                break;
            }
            cand_w.push(w_lin);
            cand_wp.push(wp_lin);
            cand_wv.push(wv_lin);
        }

        if linear_ok {
            for (idx, &new_c) in children.iter().enumerate() {
                out_w[new_c] = cand_w[idx];
                out_wp[new_c] = cand_wp[idx];
                out_wv[new_c] = cand_wv[idx];
                out_nu[new_c] = nu_tilde[old_anc].max(0.0);
            }
        } else {
            for &new_c in &children {
                out_w[new_c] = macros[old_anc];
                out_wp[new_c] = macros_prev[old_anc];
                out_wv[new_c] = wave[old_anc];
                out_nu[new_c] = nu_tilde[old_anc].max(0.0);
            }
        }
    }

    (out_w, out_wp, out_wv, out_nu)
}

pub(super) fn remap_particles(
    particles: &mut [Particle3D],
    leaves: &BTreeMap<CellKey, ()>,
    new_keys: &[CellKey],
    config: OctreeAmrConfig,
) {
    if particles.is_empty() {
        return;
    }
    let key_to_id: BTreeMap<CellKey, usize> =
        new_keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
    for p in particles {
        if let Some(fine_key) = CellKey::locate_at_level(config, config.max_level, p.x)
            && let Some(leaf_key) = find_containing_leaf(fine_key, leaves, config.z_slab_2d)
            && let Some(&new_id) = key_to_id.get(&leaf_key)
        {
            p.cell = new_id;
        }
    }
}
