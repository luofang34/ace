use crate::{
    FlowOperator, IdealGas, Mesh, Primitive as AxiPrimitive, SolverConfig, SphereGrid, solve,
};

use super::{
    FaceBoundary3D, PlanetaryGas, PlanetaryGasPreset, Primitive3D, TimeIntegrationMode,
    Ugkwp3DConfig, Ugkwp3DSolver, UnstructuredMesh3D,
};

fn channel_bcs(bottom: FaceBoundary3D, top: FaceBoundary3D) -> [FaceBoundary3D; 6] {
    let p = FaceBoundary3D::Periodic {
        partner_face: 0,
        shift: [0.0; 3],
    };
    [
        p,
        p,
        bottom,
        top,
        FaceBoundary3D::Symmetry,
        FaceBoundary3D::Symmetry,
    ]
}

fn rayleigh_pitot_p02(gamma: f64, mach: f64, p_inf: f64) -> f64 {
    let m2 = mach * mach;
    let ratio = (((gamma + 1.0).powi(2) * m2) / (4.0 * gamma * m2 - 2.0 * (gamma - 1.0)))
        .powf(gamma / (gamma - 1.0))
        * (1.0 - gamma + 2.0 * gamma * m2)
        / (gamma + 1.0);
    p_inf * ratio
}

#[test]
fn all_six_planetary_gases_round_trip_conservatively_across_temperatures()
-> Result<(), Box<dyn std::error::Error>> {
    for preset in [
        PlanetaryGasPreset::EarthAir,
        PlanetaryGasPreset::EarthVleo200km,
        PlanetaryGasPreset::MarsCo2,
        PlanetaryGasPreset::VenusCo2,
        PlanetaryGasPreset::TitanN2Ch4,
        PlanetaryGasPreset::JupiterH2He,
    ] {
        for two_temp in [false, true] {
            let gas = preset.into_gas(two_temp);
            gas.validate()?;
            for &temp in &[150.0_f64, 300.0, 1_500.0, 4_000.0] {
                let rho = 0.05;
                let prim = Primitive3D {
                    density: rho,
                    velocity: [420.0, -85.0, 35.0],
                    pressure: rho * gas.gas_constant() * temp,
                    temperature_tr: temp,
                    temperature_v: if two_temp { 0.65 * temp + 80.0 } else { temp },
                };
                let w = gas.conservative(prim);
                let rt = gas.primitive(w, 0)?;
                assert!((rt.density - prim.density).abs() / prim.density < 1.0e-12);
                assert!((rt.pressure - prim.pressure).abs() / prim.pressure < 1.0e-11);
                assert!(
                    (rt.temperature_tr - prim.temperature_tr).abs() / prim.temperature_tr < 1.0e-11
                );
                if two_temp && gas.vibrational_energy_eq(5_000.0) > 0.0 {
                    assert!(
                        (rt.temperature_v - prim.temperature_v).abs() / prim.temperature_v < 1.0e-5,
                        "2-T Tv round-trip mismatch for {preset:?} at {temp} K"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn multi_planet_fourier_conduction_matches_analytic_prandtl()
-> Result<(), Box<dyn std::error::Error>> {
    let presets = [
        ("mars_co2", PlanetaryGasPreset::MarsCo2, 180.0, 230.0),
        ("venus_co2", PlanetaryGasPreset::VenusCo2, 320.0, 380.0),
        ("titan_n2_ch4", PlanetaryGasPreset::TitanN2Ch4, 90.0, 130.0),
        (
            "jupiter_h2_he",
            PlanetaryGasPreset::JupiterH2He,
            140.0,
            190.0,
        ),
    ];
    for (name, preset, t_cold, t_hot) in presets {
        let mut gas = preset.into_gas(false);
        let t_mean = 0.5 * (t_cold + t_hot);
        gas.ref_temperature_k = t_mean;
        let r = gas.gas_constant();
        let height = 1.0;
        let p0 = r * t_mean;
        let mu = 2.5e-3 * height * p0 / (0.5 * std::f64::consts::PI * r * t_mean).sqrt();
        gas.ref_viscosity_override = Some(mu);

        let bcs = channel_bcs(
            FaceBoundary3D::IsothermalWall {
                temperature_k: t_cold,
                velocity: [0.0; 3],
                accommodation: 1.0,
            },
            FaceBoundary3D::IsothermalWall {
                temperature_k: t_hot,
                velocity: [0.0; 3],
                accommodation: 1.0,
            },
        );
        let mesh = UnstructuredMesh3D::stretched_channel(
            [0.0; 3],
            [0.2, height, 0.2],
            [2, 12, 1],
            1.2,
            bcs,
        )?;
        let init_prim = Primitive3D {
            density: 1.0,
            velocity: [0.0; 3],
            pressure: p0,
            temperature_tr: t_mean,
            temperature_v: t_mean,
        };
        let mut solver = Ugkwp3DSolver::new(
            Ugkwp3DConfig {
                cfl: 0.5,
                reference_particle_mass: 0.0,
                seed: 13,
                turbulence_enabled: false,
                time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                    pseudo_cfl: 250.0,
                    preconditioned: false,
                },
                first_order_steps: 2,
            },
            gas,
            init_prim,
            mesh.clone(),
            &vec![init_prim; mesh.num_cells()],
        )?;
        let mut diag = solver.diagnostics();
        for _ in 0..500 {
            diag = solver.step(None)?;
        }
        let g = gas.gamma_tr(t_mean);
        let kappa = mu * (g * r / (g - 1.0)) / gas.prandtl(t_mean);
        let q_exact = kappa * (t_hot - t_cold) / height;
        let rel_err = (diag.peak_wall_heat_flux_w_m2 - q_exact).abs() / q_exact;
        assert!(
            rel_err < 0.04,
            "{name} Fourier heat flux err {rel_err:.4} >= 4% (q_num={:.2}, q_exact={q_exact:.2})",
            diag.peak_wall_heat_flux_w_m2
        );
    }
    Ok(())
}

#[test]
fn three_axis_rotational_invariance_holds_to_machine_precision()
-> Result<(), Box<dyn std::error::Error>> {
    let mut gas = PlanetaryGas::argon();
    let t_ref = 280.0;
    let r = gas.gas_constant();
    let p0 = r * t_ref;
    let mu = 0.05;
    gas.ref_viscosity_override = Some(mu);
    gas.ref_temperature_k = t_ref;
    let u_wall = 25.0;

    let run_oriented =
        |flow_axis: usize, shear_axis: usize| -> Result<[f64; 3], Box<dyn std::error::Error>> {
            let mut v_top = [0.0_f64; 3];
            v_top[flow_axis] = u_wall;
            let w_bot = FaceBoundary3D::IsothermalWall {
                temperature_k: t_ref,
                velocity: [0.0; 3],
                accommodation: 1.0,
            };
            let w_top = FaceBoundary3D::IsothermalWall {
                temperature_k: t_ref,
                velocity: v_top,
                accommodation: 1.0,
            };
            let mut dims = [1usize; 3];
            dims[flow_axis] = 4;
            dims[shear_axis] = 8;
            let mut bcs = [FaceBoundary3D::Symmetry; 6];
            bcs[2 * flow_axis] = FaceBoundary3D::Periodic {
                partner_face: 0,
                shift: [0.0; 3],
            };
            bcs[2 * flow_axis + 1] = FaceBoundary3D::Periodic {
                partner_face: 0,
                shift: [0.0; 3],
            };
            bcs[2 * shear_axis] = w_bot;
            bcs[2 * shear_axis + 1] = w_top;

            let mesh = UnstructuredMesh3D::cartesian_box([0.0; 3], [0.4, 0.4, 0.4], dims, bcs)?;
            let fs = Primitive3D {
                density: 1.0,
                velocity: [0.0; 3],
                pressure: p0,
                temperature_tr: t_ref,
                temperature_v: t_ref,
            };
            let mut solver = Ugkwp3DSolver::new(
                Ugkwp3DConfig {
                    cfl: 0.45,
                    reference_particle_mass: 0.0,
                    seed: 21,
                    turbulence_enabled: false,
                    time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                        pseudo_cfl: 40.0,
                        preconditioned: false,
                    },
                    first_order_steps: 2,
                },
                gas,
                fs,
                mesh.clone(),
                &vec![fs; mesh.num_cells()],
            )?;
            for _ in 0..40 {
                solver.step(None)?;
            }
            let diag = solver.diagnostics();
            let p_first = gas.primitive(solver.macros()[0], 0)?;
            Ok([
                diag.force_n[flow_axis].abs(),
                p_first.velocity[flow_axis],
                p_first.temperature_tr,
            ])
        };

    let xy = run_oriented(0, 1)?;
    let yz = run_oriented(1, 2)?;
    let zx = run_oriented(2, 0)?;
    for idx in 0..3 {
        let scale = xy[idx].abs().max(1.0);
        assert!(
            (xy[idx] - yz[idx]).abs() / scale < 1.0e-11
                && (xy[idx] - zx[idx]).abs() / scale < 1.0e-11,
            "axis invariance mismatch at metric {idx}: xy={xy:?}, yz={yz:?}, zx={zx:?}"
        );
    }
    Ok(())
}

#[test]
fn mach6_mars_co2_two_temperature_wedge_matches_rayleigh_pitot_and_excites_vibration()
-> Result<(), Box<dyn std::error::Error>> {
    let mut gas = PlanetaryGas::mars_co2(true);
    let (t_inf, p_inf, mach) = (200.0, 1_200.0, 6.0);
    gas.ref_temperature_k = t_inf;
    let mesh = UnstructuredMesh3D::body_fitted_sphere_wedge(
        0.1,
        0.16,
        14,
        10,
        1.5,
        0.04,
        FaceBoundary3D::IsothermalWall {
            temperature_k: 300.0,
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
    )?;
    let rho_inf = p_inf / (gas.gas_constant() * t_inf);
    let a_inf = (gas.gamma_tr(t_inf) * p_inf / rho_inf).sqrt();
    let fs = Primitive3D {
        density: rho_inf,
        velocity: [mach * a_inf, 0.0, 0.0],
        pressure: p_inf,
        temperature_tr: t_inf,
        temperature_v: t_inf,
    };
    let mut solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 0.0,
            seed: 5,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                pseudo_cfl: 20.0,
                preconditioned: false,
            },
            first_order_steps: 20,
        },
        gas,
        fs,
        mesh.clone(),
        &vec![fs; mesh.num_cells()],
    )?;
    let mut diag = solver.diagnostics();
    for _ in 0..160 {
        diag = solver.step(None)?;
    }
    let p02 = rayleigh_pitot_p02(gas.gamma_tr(t_inf), mach, p_inf);
    let rel_err = (diag.max_wall_pressure_pa - p02).abs() / p02;
    assert!(
        rel_err < 0.15,
        "Mars 2-T Rayleigh-Pitot err {rel_err:.4} >= 15% (p_wall={:.1}, p02={p02:.1})",
        diag.max_wall_pressure_pa
    );
    assert!(diag.peak_wall_heat_flux_w_m2 > 0.0);
    let mut max_tv = 0.0_f64;
    for (c, &w) in solver.macros().iter().enumerate() {
        max_tv = max_tv.max(gas.primitive(w, c)?.temperature_v);
    }
    assert!(
        max_tv > t_inf + 50.0,
        "expected Mars post-shock vibrational excitation above {t_inf}, got max_tv={max_tv:.1}"
    );
    Ok(())
}

#[test]
fn ugkwp3d_mach6_earth_wedge_agrees_with_axisymmetric_ace_cfd_reference()
-> Result<(), Box<dyn std::error::Error>> {
    let mut gas = PlanetaryGas::earth_air(false);
    let (t_inf, p_inf, mach, t_wall) = (220.0, 5_000.0, 6.0, 500.0);
    gas.ref_temperature_k = t_inf;
    let r_gas = gas.gas_constant();
    let gamma = gas.gamma_tr(t_inf);
    let rho_inf = p_inf / (r_gas * t_inf);
    let a_inf = (gamma * p_inf / rho_inf).sqrt();
    let u_inf = mach * a_inf;

    // 1. Mature Eilmer-calibrated axisymmetric Navier-Stokes solver in ace-cfd
    let mu = gas.viscosity(t_inf);
    let cp = gamma * r_gas / (gamma - 1.0);
    let ideal = IdealGas {
        gamma,
        gas_constant: r_gas,
        viscosity: mu,
        conductivity: cp * mu / gas.prandtl(t_inf),
    };
    let axi_mesh = Mesh::sphere(SphereGrid {
        radius: 0.1,
        outer_radius: 0.16,
        radial_cells: 16,
        angular_cells: 12,
        stretching: 1.5,
        shock_shape_mach: Some(mach),
    })?;
    let op = FlowOperator::new(
        axi_mesh,
        ideal,
        AxiPrimitive {
            density: rho_inf,
            velocity: [u_inf, 0.0, 0.0],
            pressure: p_inf,
        },
        t_wall,
    )?;
    let axi_sol = solve(
        &op,
        SolverConfig {
            cfl: 0.4,
            max_steps: 2_500,
            first_order_steps: 100,
            check_interval: 100,
            residual_tolerance: 1.0e-5,
            heat_flux_tolerance: 1.0e-4,
        },
        None,
    )?;
    let p_axi = axi_sol
        .wall
        .iter()
        .map(|w| w.pressure)
        .fold(0.0_f64, f64::max);

    // 2. Unified 3D UGKWP solver on matching sphere wedge & isothermal wall
    let wedge = UnstructuredMesh3D::body_fitted_sphere_wedge(
        0.1,
        0.16,
        16,
        12,
        1.5,
        0.04,
        FaceBoundary3D::IsothermalWall {
            temperature_k: t_wall,
            velocity: [0.0; 3],
            accommodation: 1.0,
        },
    )?;
    let fs = Primitive3D {
        density: rho_inf,
        velocity: [u_inf, 0.0, 0.0],
        pressure: p_inf,
        temperature_tr: t_inf,
        temperature_v: t_inf,
    };
    let mut ugk = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.4,
            reference_particle_mass: 0.0,
            seed: 5,
            turbulence_enabled: false,
            time_mode: TimeIntegrationMode::ImplicitSteadyLuSus {
                pseudo_cfl: 20.0,
                preconditioned: false,
            },
            first_order_steps: 20,
        },
        gas,
        fs,
        wedge.clone(),
        &vec![fs; wedge.num_cells()],
    )?;
    let mut diag = ugk.diagnostics();
    for _ in 0..180 {
        diag = ugk.step(None)?;
    }

    let p02 = rayleigh_pitot_p02(gamma, mach, p_inf);
    let axi_err = (p_axi - p02).abs() / p02;
    let ugk_err = (diag.max_wall_pressure_pa - p02).abs() / p02;
    let cross_gap = (diag.max_wall_pressure_pa - p_axi).abs() / p_axi.max(1.0e-12);
    assert!(
        axi_err < 0.10 && ugk_err < 0.10 && cross_gap < 0.10,
        "Mach-6 cross-solver mismatch: p02={p02:.1}, axi={p_axi:.1} ({axi_err:.3}), ugk3d={:.1} ({ugk_err:.3}), gap={cross_gap:.3}",
        diag.max_wall_pressure_pa
    );
    Ok(())
}
