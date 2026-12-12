use mbd_core::GasSpecies;

use super::super::mesh::{
    AnnularRdeMeshConfig, FaceBoundary3D, UnstructuredMesh3D, UnwrappedRdeMeshConfig,
};
use super::super::octree::{OctreeAmrConfig, SolutionAmrConfig, build_octree_mesh_unbounded};
use super::*;

#[test]
fn cj_and_1d_h2_air_detonation_matches_nasa7_theory_and_conserves_species() {
    let mix = ReactiveMixture::two_step_h2_air();
    let y_react = mix.mass_fractions_from_moles(&[
        (GasSpecies::H2, 2.0),
        (GasSpecies::O2, 1.0),
        (GasSpecies::N2, 3.76),
    ]);
    let y_prod = mix.mass_fractions_from_moles(&[(GasSpecies::H2O, 2.0), (GasSpecies::N2, 3.76)]);
    let cj = compute_cj_detonation(&mix, 300.0, 101_325.0, &y_react, &y_prod);
    assert!(
        (1_850.0..=2_150.0).contains(&cj.wave_speed_m_s),
        "H2-air D_CJ = {}",
        cj.wave_speed_m_s
    );
    assert!(cj.pressure_vn_pa > cj.pressure_cj_pa);
    assert!(cj.pressure_cj_pa > 1.2e6);

    // 1D ZND/CJ detonation tube (0.12 m, 120 cells) initiated with high-P/T driver zone
    let nx = 200;
    let len = 0.20;
    let mesh = UnstructuredMesh3D::cartesian_box(
        [0.0, 0.0, 0.0],
        [len, 0.005, 0.005],
        [nx, 1, 1],
        [
            FaceBoundary3D::AdiabaticWall {
                velocity: [0.0; 3],
                accommodation: 1.0,
            },
            FaceBoundary3D::Outflow,
            FaceBoundary3D::Symmetry,
            FaceBoundary3D::Symmetry,
            FaceBoundary3D::Symmetry,
            FaceBoundary3D::Symmetry,
        ],
    )
    .unwrap();
    let r1 = mix.specific_gas_constant(&y_react);
    let r2 = mix.specific_gas_constant(&y_prod);
    let init: Vec<ReactivePrimitive> = (0..nx)
        .map(|i| {
            let ign = i < 12;
            let t = if ign { 2_800.0 } else { 300.0 };
            let p = if ign { 2.6e6 } else { 101_325.0 };
            let y = if ign { y_prod } else { y_react };
            let r = if ign { r2 } else { r1 };
            ReactivePrimitive {
                density: p / (r * t),
                velocity: [0.0; 3],
                pressure: p,
                temperature_k: t,
                mass_fractions: y,
            }
        })
        .collect();

    let mut solver = ReactiveDetonationSolver::new(
        ReactiveDetonationConfig {
            cfl: 0.35,
            second_order: true,
            mechanism: ReactionMechanism::default_h2_two_step(),
            injector_mass_fractions: y_react,
            reference_cj_speed_m_s: cj.wave_speed_m_s,
            reference_inlet_pt_pa: 101_325.0,
            isolator_exit_x_m: None,
            unstart_pressure_factor: 2.0,
        },
        mix,
        mesh,
        &init,
    )
    .unwrap();

    // Measure after relaxation from driver onto self-sustained CJ wave
    solver.run_steps(160).unwrap();
    let x1 = shock_front_x(&solver, 6.0e5);
    let t1 = solver.diagnostics().time_s;
    solver.run_steps(160).unwrap();
    let diag = solver.diagnostics();
    let x2 = shock_front_x(&solver, 6.0e5);
    let d_meas = (x2 - x1) / (diag.time_s - t1).max(1.0e-12);
    let rel_err = (d_meas - cj.wave_speed_m_s).abs() / cj.wave_speed_m_s;
    eprintln!(
        "[1D H2/Air Detonation] x1={x1:.4} x2={x2:.4} t1={t1:.3e} t2={:.3e} D_CJ={:.1} m/s, D_meas={:.1} m/s, rel_err={:.2}%, p_cj={:.2} MPa, p_max={:.2} MPa, err_sp={:.2e}",
        diag.time_s,
        cj.wave_speed_m_s,
        d_meas,
        100.0 * rel_err,
        cj.pressure_cj_pa * 1e-6,
        diag.max_pressure_pa * 1e-6,
        diag.max_species_balance_err
    );
    assert!(x1 > 0.02 && x2 < len - 0.01, "x1={x1}, x2={x2}");
    assert!(
        rel_err < 0.05,
        "D_meas={d_meas} vs D_CJ={}",
        cj.wave_speed_m_s
    );
    assert!(diag.max_pressure_pa > cj.pressure_cj_pa);
    assert!(diag.max_species_balance_err < 1.0e-12);
}

#[test]
fn seven_species_h2_and_six_species_ch4_ignition_conserve_mass_and_release_heat() {
    let mix7 = ReactiveMixture::h2_air_7sp();
    let y7 = mix7.mass_fractions_from_moles(&[
        (GasSpecies::H2, 2.0),
        (GasSpecies::O2, 1.0),
        (GasSpecies::N2, 3.76),
    ]);
    let p7 = ReactivePrimitive {
        density: 1.5,
        velocity: [0.0; 3],
        pressure: 8.0e5,
        temperature_k: 1_800.0,
        mass_fractions: y7,
    };
    let mut u7 = mix7.conserved(&p7);
    let e_before = u7.total_energy;
    let m_before = u7.mass;
    let mut max_q = 0.0_f64;
    for _ in 0..250 {
        let q = super::kinetics::step_chemistry_cell(
            ReactionMechanism::HydrogenAir7Species,
            &mix7,
            &mut u7,
            2.0e-6,
        );
        max_q = max_q.max(q.abs());
    }
    let end7 = mix7.primitive(&u7, 0).unwrap();
    assert!((u7.mass - m_before).abs() < 1.0e-14);
    assert!((u7.total_energy - e_before).abs() / e_before.abs() < 1.0e-14);
    assert!(
        end7.mass_fractions[5] > 0.05,
        "expected H2O formation: {:?}",
        end7.mass_fractions
    );
    assert!(end7.temperature_k > 2_000.0, "T_end={}", end7.temperature_k);
    assert!(max_q > 1.0e6);

    let mix6 = ReactiveMixture::ch4_o2_6sp();
    let y6 = mix6.mass_fractions_from_moles(&[
        (GasSpecies::CH4, 1.0),
        (GasSpecies::O2, 2.0),
        (GasSpecies::N2, 7.52),
    ]);
    let p6 = ReactivePrimitive {
        density: 2.0,
        velocity: [0.0; 3],
        pressure: 1.0e6,
        temperature_k: 1_900.0,
        mass_fractions: y6,
    };
    let mut u6 = mix6.conserved(&p6);
    for _ in 0..20 {
        super::kinetics::step_chemistry_cell(
            ReactionMechanism::MethaneOx6Species,
            &mix6,
            &mut u6,
            2.0e-5,
        );
    }
    let end6 = mix6.primitive(&u6, 0).unwrap();
    assert!(end6.mass_fractions[3] + end6.mass_fractions[4] > 0.05);
}

#[test]
fn unwrapped_2d_rde_channel_sustains_detonation_wave_with_positive_eap_and_injector_blocking() {
    let mix = ReactiveMixture::two_step_h2_air();
    let y_inj = mix.mass_fractions_from_moles(&[
        (GasSpecies::H2, 2.0),
        (GasSpecies::O2, 1.0),
        (GasSpecies::N2, 3.76),
    ]);
    let y_prod = mix.mass_fractions_from_moles(&[(GasSpecies::H2O, 2.0), (GasSpecies::N2, 3.76)]);
    let p0_inj = 6.5e5;
    let mesh = UnstructuredMesh3D::unwrapped_rde_2d(UnwrappedRdeMeshConfig {
        circumference_m: 0.16,
        axial_length_m: 0.06,
        slab_thickness_m: 0.005,
        n_theta: 32,
        n_axial: 12,
        plenum_pressure_pa: p0_inj,
        plenum_temperature_k: 450.0,
        injector_area_ratio: 0.45,
        outlet_back_pressure_pa: None,
    })
    .unwrap();

    let n = mesh.num_cells();
    let r_inj = mix.specific_gas_constant(&y_inj);
    let r_prod = mix.specific_gas_constant(&y_prod);
    let init: Vec<ReactivePrimitive> = (0..n)
        .map(|c| {
            let [x, y, _] = mesh.cell_centers[c];
            let hotspot = x < 0.025 && y < 0.025;
            let fill = y < 0.025;
            if hotspot {
                let p = 1.6e6;
                let t = 2_700.0;
                ReactivePrimitive {
                    density: p / (r_prod * t),
                    velocity: [1_200.0, 200.0, 0.0],
                    pressure: p,
                    temperature_k: t,
                    mass_fractions: y_prod,
                }
            } else if fill {
                let p = 2.0e5;
                let t = 380.0;
                ReactivePrimitive {
                    density: p / (r_inj * t),
                    velocity: [0.0, 220.0, 0.0],
                    pressure: p,
                    temperature_k: t,
                    mass_fractions: y_inj,
                }
            } else {
                let p = 1.5e5;
                let t = 1_600.0;
                ReactivePrimitive {
                    density: p / (r_prod * t),
                    velocity: [0.0, 500.0, 0.0],
                    pressure: p,
                    temperature_k: t,
                    mass_fractions: y_prod,
                }
            }
        })
        .collect();

    let mut solver = ReactiveDetonationSolver::new(
        ReactiveDetonationConfig {
            cfl: 0.35,
            second_order: false,
            mechanism: ReactionMechanism::default_h2_two_step(),
            injector_mass_fractions: y_inj,
            reference_cj_speed_m_s: 1_970.0,
            reference_inlet_pt_pa: 3.5e5,
            isolator_exit_x_m: None,
            unstart_pressure_factor: 2.0,
        },
        mix,
        mesh,
        &init,
    )
    .unwrap();

    let diag = solver.run_steps(120).unwrap();
    eprintln!(
        "[2D RDE Channel] p_max={:.2} MPa, T_max={:.0} K, q_max={:.2e} W/m3, blocked={:.2}%, EAP_gain={:.3}, thrust={:.2} N",
        diag.max_pressure_pa * 1e-6,
        diag.max_temperature_k,
        diag.peak_heat_release_w_m3,
        diag.blocked_injector_fraction * 100.0,
        diag.eap_gain_ratio,
        diag.net_thrust_n,
    );
    assert!(diag.max_pressure_pa > p0_inj);
    assert!(diag.blocked_injector_fraction > 0.0 && diag.blocked_injector_fraction < 0.9);
    assert!(
        diag.eap_gain_ratio > 1.0,
        "eap_gain={}",
        diag.eap_gain_ratio
    );
    assert!(diag.net_thrust_n > 0.0);
    assert!(diag.max_species_balance_err < 1.0e-12);
}

#[test]
fn coupled_inlet_isolator_rde_separates_stable_operation_from_unstart_expulsion() {
    let mix = ReactiveMixture::two_step_h2_air();
    let nominal_cfg = CoupledInletRdeConfig {
        isolator_length_m: 0.14,
        combustor_length_m: 0.12,
        channel_height_m: 0.04,
        nx_isolator: 14,
        nx_combustor: 12,
        ny_cells: 4,
        combustor_subcycles: 4,
        inlet_pressure_pa: 60_000.0,
        inlet_temperature_k: 450.0,
        inlet_velocity_x: 1_450.0,
        plenum_pressure_pa: 1.5e5,
        plenum_temperature_k: 400.0,
        fuel_equivalence: 0.25,
        mechanism: ReactionMechanism::Frozen,
    };
    let mut stable_solver = CoupledInletRdeSolver::new(nominal_cfg, mix).unwrap();
    let d_stable = stable_solver.step_coupled(15).unwrap();

    let high_bp_cfg = CoupledInletRdeConfig {
        plenum_pressure_pa: 1.2e6,
        fuel_equivalence: 1.25,
        inlet_velocity_x: 750.0,
        mechanism: ReactionMechanism::default_h2_two_step(),
        ..nominal_cfg
    };
    let mut unstart_solver = CoupledInletRdeSolver::new(high_bp_cfg, mix).unwrap();
    let d_unstart = unstart_solver.step_coupled(220).unwrap();
    eprintln!(
        "[Coupled Isolator-RDE] stable front_x={:.4} m (unstarted={}), high-bp front_x={:.4} m (unstarted={})",
        d_stable.shock_train_front_x_m,
        d_stable.inlet_unstarted,
        d_unstart.shock_train_front_x_m,
        d_unstart.inlet_unstarted,
    );
    assert!(!d_stable.inlet_unstarted);
    assert!(d_unstart.inlet_unstarted);
    assert!(d_unstart.shock_train_front_x_m < d_stable.shock_train_front_x_m);
}

#[test]
fn annular_3d_sector_gcl_and_conservative_reactive_amr_with_vtu_export() {
    let annular = UnstructuredMesh3D::annular_rde_3d(AnnularRdeMeshConfig {
        inner_radius_m: 0.08,
        outer_radius_m: 0.10,
        axial_length_m: 0.12,
        sector_angle_rad: 2.0 * core::f64::consts::PI,
        dims: [4, 2, 12],
        headwall_bc: FaceBoundary3D::Outflow,
        outlet_bc: FaceBoundary3D::Outflow,
        wall_temperature_k: None,
    })
    .unwrap();
    let max_gcl = max_mesh_gcl_error(&annular);
    assert!(max_gcl < 1.0e-12, "annular GCL={max_gcl}");

    // Conservative multi-species reactive octree AMR check
    let mix = ReactiveMixture::two_step_h2_air();
    let y_react = mix.mass_fractions_from_moles(&[
        (GasSpecies::H2, 2.0),
        (GasSpecies::O2, 1.0),
        (GasSpecies::N2, 3.76),
    ]);
    let oct_mesh = build_octree_mesh_unbounded(
        OctreeAmrConfig {
            bounds_min: [0.0, 0.0, 0.0],
            bounds_max: [0.2, 0.05, 0.01],
            root_dims: [8, 2, 1],
            max_level: 2,
            refine_band_factor: 1.0,
            z_slab_2d: true,
        },
        [FaceBoundary3D::Outflow; 6],
    )
    .unwrap();
    let init: Vec<ReactivePrimitive> = (0..oct_mesh.num_cells())
        .map(|c| {
            let hot = oct_mesh.cell_centers[c][0] < 0.05;
            ReactivePrimitive {
                density: if hot { 3.5 } else { 1.0 },
                velocity: [0.0; 3],
                pressure: if hot { 1.8e6 } else { 1.0e5 },
                temperature_k: if hot { 2_400.0 } else { 300.0 },
                mass_fractions: y_react,
            }
        })
        .collect();
    let mut solver = ReactiveDetonationSolver::new(
        ReactiveDetonationConfig {
            cfl: 0.3,
            second_order: false,
            mechanism: ReactionMechanism::default_h2_two_step(),
            injector_mass_fractions: y_react,
            reference_cj_speed_m_s: 1_970.0,
            reference_inlet_pt_pa: 1.0e5,
            isolator_exit_x_m: None,
            unstart_pressure_factor: 2.0,
        },
        mix,
        oct_mesh,
        &init,
    )
    .unwrap();
    solver.run_steps(3).unwrap();
    let rep = solver
        .adapt_octree_reactive(&SolutionAmrConfig {
            min_level: 0,
            max_level: 2,
            refine_threshold: 0.25,
            coarsen_threshold: 0.02,
            max_cells: 500,
            vorticity_weight: 0.0,
            q_criterion_weight: 0.0,
            density_grad_weight: 0.8,
            pressure_grad_weight: 0.8,
            shock_weight: 0.8,
            heat_release_weight: 1.5,
            species_grad_weight: 1.0,
            protect_body_band: false,
        })
        .unwrap();
    let rel_mass_err = (rep.mass_after_kg - rep.mass_before_kg).abs() / rep.mass_before_kg;
    eprintln!(
        "[Reactive Octree AMR] cells {} -> {} (+{} splits), mass_rel_err={:.2e}",
        rep.cells_before, rep.cells_after, rep.cells_refined, rel_mass_err
    );
    assert!(rep.cells_after > rep.cells_before);
    assert!(rel_mass_err < 1.0e-13);

    let mut vtu = Vec::new();
    write_reactive_vtu(&solver, &mut vtu).unwrap();
    let xml = String::from_utf8(vtu).unwrap();
    assert!(xml.contains("heat_release_w_m3"));
}

fn shock_front_x(solver: &ReactiveDetonationSolver, p_thresh: f64) -> f64 {
    let prims = solver.primitives().unwrap();
    let mut front = 0.0_f64;
    for (c, p) in prims.iter().enumerate() {
        if p.pressure > p_thresh {
            front = front.max(solver.mesh().cell_centers[c][0]);
        }
    }
    front
}

fn max_mesh_gcl_error(mesh: &UnstructuredMesh3D) -> f64 {
    let mut max_err = 0.0_f64;
    for c in 0..mesh.num_cells() {
        let mut s = [0.0; 3];
        for &fid in mesh.cell_faces(c) {
            let sign = if mesh.face_owner[fid] == c { 1.0 } else { -1.0 };
            let a = mesh.face_areas[fid] * sign;
            let n = mesh.face_normals[fid];
            s[0] += a * n[0];
            s[1] += a * n[1];
            s[2] += a * n[2];
        }
        let mag = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt();
        max_err = max_err.max(mag / mesh.cell_areas_scale(c));
    }
    max_err
}

trait AreaScale {
    fn cell_areas_scale(&self, cell: usize) -> f64;
}
impl AreaScale for UnstructuredMesh3D {
    fn cell_areas_scale(&self, cell: usize) -> f64 {
        let h = self.cell_size(cell);
        h * h
    }
}
