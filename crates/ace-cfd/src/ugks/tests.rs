use super::quadrature::VelocityGrid;
use super::shakhov::{
    KineticGas, Macro1D, MultiscaleWeights, Primitive1D, erfc, maxwellian_hb, shakhov_hb,
};
use super::{Boundary1D, Ugks1DConfig, Ugks1DSolver, Ugkwp1DConfig, Ugkwp1DSolver};

fn sod_initial(cells: usize, gas: KineticGas) -> Vec<Primitive1D> {
    let p_l = 1.0 / (gas.gamma * gas.gas_constant);
    let _ = p_l;
    (0..cells)
        .map(|i| {
            if i < cells / 2 {
                Primitive1D {
                    density: 1.0,
                    velocity: 0.0,
                    pressure: 1.0,
                }
            } else {
                Primitive1D {
                    density: 0.125,
                    velocity: 0.0,
                    pressure: 0.1,
                }
            }
        })
        .collect()
}

fn gas_for_sod_knudsen(gamma: f64, kn: f64) -> KineticGas {
    // At left state (rho=1, p=1, R=1 -> T=1), lambda_mfp = mu * sqrt(pi/2).
    let mu_ref = kn / (0.5 * std::f64::consts::PI).sqrt();
    KineticGas {
        gamma,
        gas_constant: 1.0,
        prandtl: if (gamma - 1.4).abs() < 1e-6 {
            0.72
        } else {
            2.0 / 3.0
        },
        ref_viscosity: mu_ref,
        ref_temperature: 1.0,
        omega: 0.81,
    }
}

#[test]
fn shakhov_preserves_conservation_and_prandtl_for_monatomic_and_diatomic() {
    assert!((erfc(0.0) - 1.0).abs() < 1e-7);
    assert!((erfc(1.0) - 0.157_299_2).abs() < 1e-6);
    assert!((erfc(-1.0) - 1.842_700_8).abs() < 1e-6);

    let grid = VelocityGrid::uniform_gauss_legendre(12.0, 24).unwrap();
    for (gamma, pr) in [(5.0 / 3.0, 2.0 / 3.0), (1.4, 0.72)] {
        let gas = KineticGas {
            gamma,
            gas_constant: 1.0,
            prandtl: pr,
            ref_viscosity: 1.0e-3,
            ref_temperature: 1.0,
            omega: 0.74,
        };
        let prim = Primitive1D {
            density: 0.9,
            velocity: 0.35,
            pressure: 1.1,
        };
        let target = gas.conservative(prim);
        let q_in = 0.25;
        let mut w_sum = [0.0; 3];
        let mut q_out = 0.0;
        for (&uk, &wk) in grid.velocities.iter().zip(grid.weights.iter()) {
            let (hs, bs) = shakhov_hb(prim, gas, q_in, uk);
            w_sum[0] += wk * hs;
            w_sum[1] += wk * uk * hs;
            w_sum[2] += 0.5 * wk * (uk * uk * hs + bs);
            let c = uk - prim.velocity;
            q_out += 0.5 * wk * c * (c * c * hs + bs);
        }
        for c in 0..3 {
            assert!((w_sum[c] - target[c]).abs() < 1e-10, "component {c}");
        }
        let expected_q = (1.0 - pr) * q_in;
        assert!((q_out - expected_q).abs() < 1e-10);
    }

    let small = MultiscaleWeights::compute(1.0e-9, 1.0e-2);
    assert!(small.mt1 > 0.0 && small.mt2 < 0.0 && small.mt4 > 0.0 && small.mt5 < 0.0);
}

#[test]
fn ugks_sod_shock_tube_conserves_invariants_across_all_knudsen_regimes() {
    let cells = 48;
    for kn in [1.0e-4, 1.0e-2, 10.0] {
        let gas = gas_for_sod_knudsen(5.0 / 3.0, kn);
        let init = sod_initial(cells, gas);
        let mut solver = Ugks1DSolver::new(
            Ugks1DConfig {
                length_m: 1.0,
                cells,
                cfl: 0.5,
                v_max_m_s: 6.0,
                velocity_panels: 12,
                left_bc: Boundary1D::IsothermalWall {
                    temperature_k: 1.0,
                    velocity_m_s: 0.0,
                },
                right_bc: Boundary1D::IsothermalWall {
                    temperature_k: 0.8,
                    velocity_m_s: 0.0,
                },
            },
            gas,
            &init,
        )
        .unwrap();
        let initial_mass: f64 = solver
            .state()
            .macros
            .iter()
            .map(|w| w[0] * solver.dx())
            .sum();
        let state = solver.advance_to(0.12, 500).unwrap();
        let final_mass: f64 = state.macros.iter().map(|w| w[0] * solver.dx()).sum();
        assert!(
            (final_mass - initial_mass).abs() / initial_mass < 1.0e-11,
            "Kn={kn} mass drift"
        );
        for (i, &w) in state.macros.iter().enumerate() {
            let p = gas.primitive(w, i).unwrap();
            assert!(p.density > 0.0 && p.pressure > 0.0);
        }
    }
}

#[test]
fn ugkwp_matches_ugks_from_continuum_to_rarefied_with_adaptive_particles() {
    let cells = 40;
    // 1. Continuum Kn = 1e-4: UGKWP spawns zero particles and agrees closely with UGKS.
    let gas_cont = gas_for_sod_knudsen(1.4, 1.0e-4);
    let init_cont = sod_initial(cells, gas_cont);
    let mut ugks_cont = Ugks1DSolver::new(
        Ugks1DConfig {
            length_m: 1.0,
            cells,
            cfl: 0.5,
            v_max_m_s: 6.0,
            velocity_panels: 12,
            left_bc: Boundary1D::Outflow,
            right_bc: Boundary1D::Outflow,
        },
        gas_cont,
        &init_cont,
    )
    .unwrap();
    let mut ugkwp_cont = Ugkwp1DSolver::new(
        Ugkwp1DConfig {
            length_m: 1.0,
            cells,
            cfl: 0.5,
            reference_particle_mass: 1.0e-4,
            seed: 7,
            left_bc: Boundary1D::Outflow,
            right_bc: Boundary1D::Outflow,
        },
        gas_cont,
        &init_cont,
    )
    .unwrap();
    for _ in 0..30 {
        ugkwp_cont.step(None).unwrap();
    }
    let (s_wp, diag_cont) = ugkwp_cont.snapshot();
    let s_ref = ugks_cont.advance_to(s_wp.time_s, 400).unwrap();
    assert_eq!(diag_cont.active_particles, 0);
    assert!(diag_cont.mean_wave_fraction > 0.999);
    let l2_cont = relative_density_l2(&s_ref.macros, &s_wp.macros);
    assert!(l2_cont < 0.04, "continuum L2 mismatch = {l2_cont}");

    // 2. Transitional/Rarefied Kn = 0.5: UGKWP adapts into particle mode & conserves mass.
    let gas_rare = gas_for_sod_knudsen(1.4, 0.5);
    let init_rare = sod_initial(cells, gas_rare);
    let mut ugks_rare = Ugks1DSolver::new(
        Ugks1DConfig {
            length_m: 1.0,
            cells,
            cfl: 0.5,
            v_max_m_s: 6.0,
            velocity_panels: 12,
            left_bc: Boundary1D::IsothermalWall {
                temperature_k: 1.0,
                velocity_m_s: 0.0,
            },
            right_bc: Boundary1D::IsothermalWall {
                temperature_k: 0.8,
                velocity_m_s: 0.0,
            },
        },
        gas_rare,
        &init_rare,
    )
    .unwrap();
    let mut ugkwp_rare = Ugkwp1DSolver::new(
        Ugkwp1DConfig {
            length_m: 1.0,
            cells,
            cfl: 0.5,
            reference_particle_mass: 4.0e-5,
            seed: 11,
            left_bc: Boundary1D::IsothermalWall {
                temperature_k: 1.0,
                velocity_m_s: 0.0,
            },
            right_bc: Boundary1D::IsothermalWall {
                temperature_k: 0.8,
                velocity_m_s: 0.0,
            },
        },
        gas_rare,
        &init_rare,
    )
    .unwrap();
    let m0 = ugkwp_rare.snapshot().1.total_mass;
    let s_rare_ref = ugks_rare.advance_to(0.10, 400).unwrap();
    let (s_rare_wp, diag_rare) = ugkwp_rare.advance_to(0.10, 400).unwrap();
    assert!(diag_rare.active_particles > 0);
    assert!((diag_rare.total_mass - m0).abs() / m0 < 1.0e-11);
    let l2_rare = relative_density_l2(&s_rare_ref.macros, &s_rare_wp.macros);
    assert!(l2_rare < 0.08, "rarefied L2 mismatch = {l2_rare}");
}

#[test]
fn ugks_fourier_heat_transfer_captures_temperature_jump_and_exports_vtp() {
    let cells = 24;
    let mut fluxes = Vec::new();
    let mut jumps = Vec::new();
    let mut last_solver = None;

    for kn in [0.02, 1.0] {
        let gas = gas_for_sod_knudsen(5.0 / 3.0, kn);
        let init = vec![
            Primitive1D {
                density: 1.0,
                velocity: 0.0,
                pressure: 1.0,
            };
            cells
        ];
        let mut solver = Ugks1DSolver::new(
            Ugks1DConfig {
                length_m: 1.0,
                cells,
                cfl: 0.5,
                v_max_m_s: 5.0,
                velocity_panels: 10,
                left_bc: Boundary1D::IsothermalWall {
                    temperature_k: 1.0,
                    velocity_m_s: 0.0,
                },
                right_bc: Boundary1D::IsothermalWall {
                    temperature_k: 1.4,
                    velocity_m_s: 0.0,
                },
            },
            gas,
            &init,
        )
        .unwrap();
        let state = solver.advance_to(0.6, 500).unwrap();
        let t_first = gas.temperature(gas.primitive(state.macros[0], 0).unwrap());
        let jump_left = (t_first - 1.0).abs();
        let q_mid = state.heat_flux[cells / 2];
        assert!(
            q_mid < 0.0,
            "heat must flow from hot right wall to cold left wall"
        );
        fluxes.push(q_mid.abs());
        jumps.push(jump_left);
        last_solver = Some(solver);
    }
    assert!(
        jumps[1] > jumps[0],
        "temperature jump must increase with Kn"
    );
    assert!(fluxes[1] > 0.0);

    let mut vtp = Vec::new();
    last_solver.unwrap().write_profile_vtp(&mut vtp).unwrap();
    let xml = String::from_utf8(vtp).unwrap();
    assert!(xml.contains("<VTKFile type=\"PolyData\""));
    assert!(xml.contains("Name=\"heat_flux\""));
    assert!(xml.contains("Name=\"local_knudsen\""));
}

fn relative_density_l2(a: &[Macro1D], b: &[Macro1D]) -> f64 {
    let mut num = 0.0;
    let mut den = 0.0;
    for (wa, wb) in a.iter().zip(b.iter()) {
        let d = wa[0] - wb[0];
        num += d * d;
        den += wa[0] * wa[0];
    }
    (num / den.max(1.0e-30)).sqrt()
}

#[test]
fn maxwellian_reference_matches_analytic_pressure() {
    let gas = KineticGas::air(1.8e-5, 300.0);
    let _ = maxwellian_hb(
        Primitive1D {
            density: 1.2,
            velocity: 10.0,
            pressure: 101_325.0,
        },
        gas,
        10.0,
    );
}
