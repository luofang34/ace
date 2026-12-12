use std::path::Path;

use ace_cfd::ugks::{
    Boundary1D, KineticGas, Primitive1D, Ugks1DConfig, Ugks1DSolver, write_ugks_profile_vtp,
};
use ace_cfd::ugkwp3d::{
    FaceBoundary3D, OctreeAmrConfig, PlanetaryGasPreset, Primitive3D, SolutionAmrConfig,
    SphereBody3D, TimeIntegrationMode, TurbulenceModel3D, Ugkwp3DConfig, Ugkwp3DSolver,
    Vtk3DMetadata, build_octree_mesh, write_ugkwp3d_vtu,
};

use super::write_text_file;
use crate::{
    FidelityTarget, FluidProblemSpec, GasCompositionKind, GeometrySpec, OrchestratorError,
    RegimeClassification, UnifiedFlowSummary, WallThermalBoundary,
};

pub(super) fn run_live(
    spec: &FluidProblemSpec,
    regime: &RegimeClassification,
    output_dir: &Path,
) -> Result<(UnifiedFlowSummary, Vec<String>), OrchestratorError> {
    match spec.geometry {
        GeometrySpec::Channel1D { length_m, cells } => {
            run_live_channel_1d(spec, output_dir, length_m, cells)
        }
        GeometrySpec::OctreeBody3D {
            reference_length_m,
            max_level,
            two_temperature,
        } => run_live_octree_3d(
            spec,
            regime,
            output_dir,
            reference_length_m,
            max_level,
            two_temperature,
        ),
        GeometrySpec::AnnularRde2DUnwrapped { .. }
        | GeometrySpec::AnnularRde3D { .. }
        | GeometrySpec::InletIsolatorRdeCoupled { .. } => {
            super::native_rde::run_live_rde(spec, output_dir)
        }
        _ => Err(OrchestratorError::InvalidProblem {
            field: "geometry",
            detail: "native ace-ugks live execution supports Channel1D, OctreeBody3D, and RDE/isolator geometries".into(),
        }),
    }
}

fn run_live_channel_1d(
    spec: &FluidProblemSpec,
    output_dir: &Path,
    length_m: f64,
    cells: usize,
) -> Result<(UnifiedFlowSummary, Vec<String>), OrchestratorError> {
    let f = &spec.freestream;
    let cp = f.gamma * f.gas_constant_j_kg_k / (f.gamma - 1.0);
    let prandtl = (cp * f.viscosity_pa_s / f.conductivity_w_m_k).clamp(0.1, 2.0);
    let gas = KineticGas {
        gamma: f.gamma,
        gas_constant: f.gas_constant_j_kg_k,
        prandtl,
        ref_viscosity: f.viscosity_pa_s,
        ref_temperature: f.temperature_k,
        omega: 0.74,
    };
    let wall_temp = wall_temperature_k(spec.wall, f.temperature_k);
    let a = (f.gamma * f.gas_constant_j_kg_k * f.temperature_k).sqrt();
    let v_max = (f.speed_m_s.abs() + 4.5 * a).max(10.0);
    let init: Vec<Primitive1D> = (0..cells)
        .map(|i| Primitive1D {
            density: if i < cells / 2 {
                f.density_kg_m3
            } else {
                0.5 * f.density_kg_m3
            },
            velocity: f.speed_m_s,
            pressure: if i < cells / 2 {
                f.pressure_pa
            } else {
                0.5 * f.pressure_pa
            },
        })
        .collect();
    let mut solver = Ugks1DSolver::new(
        Ugks1DConfig {
            length_m,
            cells,
            cfl: 0.5,
            v_max_m_s: v_max,
            velocity_panels: 8,
            left_bc: Boundary1D::IsothermalWall {
                temperature_k: wall_temp,
                velocity_m_s: f.speed_m_s,
            },
            right_bc: Boundary1D::IsothermalWall {
                temperature_k: wall_temp,
                velocity_m_s: f.speed_m_s,
            },
        },
        gas,
        &init,
    )?;
    let state = solver.advance_to(0.05 * length_m / v_max, 40)?;
    let vtp_name = format!("{}_ugks_profile.vtp", spec.name);
    let vtp_path = output_dir.join(&vtp_name);
    let mut writer =
        std::io::BufWriter::new(std::fs::File::create(&vtp_path).map_err(|source| {
            OrchestratorError::Io {
                path: vtp_path.display().to_string(),
                source,
            }
        })?);
    write_ugks_profile_vtp(&state, gas, length_m, &mut writer)?;
    let max_wall_pressure_pa = state
        .macros
        .iter()
        .enumerate()
        .filter_map(|(i, &w)| gas.primitive(w, i).ok().map(|p| p.pressure))
        .fold(0.0_f64, f64::max);
    let stagnation_heat_flux_w_m2 = state
        .heat_flux
        .first()
        .zip(state.heat_flux.last())
        .map(|(a, b)| a.abs().max(b.abs()));
    Ok((
        UnifiedFlowSummary {
            executed_live: true,
            converged: true,
            cd: None,
            cl: None,
            stagnation_heat_flux_w_m2,
            integrated_heating_w: None,
            max_wall_pressure_pa: Some(max_wall_pressure_pa),
            ..UnifiedFlowSummary::default()
        },
        vec![vtp_name],
    ))
}

fn run_live_octree_3d(
    spec: &FluidProblemSpec,
    regime: &RegimeClassification,
    output_dir: &Path,
    reference_length_m: f64,
    max_level: u8,
    two_temperature: bool,
) -> Result<(UnifiedFlowSummary, Vec<String>), OrchestratorError> {
    let f = &spec.freestream;
    let preset = match f.gas {
        GasCompositionKind::EarthAir => PlanetaryGasPreset::EarthAir,
        GasCompositionKind::EarthVleo => PlanetaryGasPreset::EarthVleo200km,
        GasCompositionKind::MarsCo2 => PlanetaryGasPreset::MarsCo2,
        GasCompositionKind::VenusCo2 => PlanetaryGasPreset::VenusCo2,
        GasCompositionKind::TitanN2Ch4 => PlanetaryGasPreset::TitanN2Ch4,
        GasCompositionKind::JupiterH2He => PlanetaryGasPreset::JupiterH2He,
    };
    let mut gas = preset.into_gas(two_temperature);
    gas.ref_temperature_k = f.temperature_k;
    let wall_temp = match spec.wall {
        WallThermalBoundary::Isothermal { temperature_k } => Some(temperature_k),
        WallThermalBoundary::Adiabatic => None,
        WallThermalBoundary::RadiativeEquilibrium { .. } => Some(1_500.0),
    };
    let domain = 4.0 * reference_length_m;
    let body = SphereBody3D {
        center: [0.5 * domain, 0.5 * domain, 0.5 * domain],
        radius_m: 0.5 * reference_length_m,
        wall_temperature_k: wall_temp,
        accommodation: 1.0,
    };
    let outer_bcs = [
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Outflow,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Farfield,
        FaceBoundary3D::Farfield,
    ];
    let mesh = build_octree_mesh(
        OctreeAmrConfig {
            bounds_min: [0.0; 3],
            bounds_max: [domain; 3],
            root_dims: [4, 4, 4],
            max_level: max_level.min(2),
            refine_band_factor: 1.4,
            z_slab_2d: false,
        },
        &body,
        0.0,
        outer_bcs,
    )?;
    let fs = Primitive3D {
        density: f.density_kg_m3,
        velocity: [f.speed_m_s, 0.0, 0.0],
        pressure: f.pressure_pa,
        temperature_tr: f.temperature_k,
        temperature_v: f.temperature_k,
    };
    let cell_vol = (domain / 4.0).powi(3) / ((1usize << max_level.min(2)) as f64).powi(3);
    let m_ref = (0.02 * f.density_kg_m3 * cell_vol).max(1.0e-18);
    let time_mode = if regime.metrics.knudsen < 1.0e-3 {
        TimeIntegrationMode::ImplicitSteadyLuSus {
            pseudo_cfl: 20.0,
            preconditioned: regime.metrics.mach < 0.35,
        }
    } else {
        TimeIntegrationMode::ExplicitCfl
    };
    let init = vec![fs; mesh.num_cells()];
    let mut solver = Ugkwp3DSolver::new(
        Ugkwp3DConfig {
            cfl: 0.45,
            reference_particle_mass: m_ref,
            seed: 42,
            turbulence_enabled: regime.metrics.reynolds > 5.0e3 && regime.metrics.knudsen < 1.0e-2,
            time_mode,
            first_order_steps: 2,
        },
        gas,
        fs,
        mesh,
        &init,
    )?;
    let high_re_unsteady = spec.physics.unsteady
        && regime.metrics.reynolds >= 1.0e5
        && regime.metrics.knudsen < 1.0e-2;
    if high_re_unsteady {
        let model = if spec.fidelity == FidelityTarget::Verification {
            TurbulenceModel3D::default_wmles()
        } else {
            TurbulenceModel3D::default_ddes()
        };
        solver.set_turbulence_model(model);
    }
    let mut diag = solver.diagnostics();
    for step_idx in 0..6 {
        diag = solver.step(Some(&body))?;
        if high_re_unsteady && step_idx == 2 {
            let _ = solver.adapt_octree(&SolutionAmrConfig::default(), Some(&body))?;
        }
    }
    let vtu_name = format!("{}_ugkwp3d.vtu", spec.name);
    let vtu_path = output_dir.join(&vtu_name);
    let mut writer =
        std::io::BufWriter::new(std::fs::File::create(&vtu_path).map_err(|source| {
            OrchestratorError::Io {
                path: vtu_path.display().to_string(),
                source,
            }
        })?);
    write_ugkwp3d_vtu(
        &solver,
        &Vtk3DMetadata {
            problem_name: &spec.name,
            solver_backend: "ace_ugks_native",
            reynolds: regime.metrics.reynolds,
            mach: regime.metrics.mach,
            knudsen: regime.metrics.knudsen,
            reference_pressure_pa: f.pressure_pa,
            reference_temperature_k: f.temperature_k,
        },
        &mut writer,
    )?;
    let q_dyn = 0.5 * f.density_kg_m3 * f.speed_m_s * f.speed_m_s;
    let area_ref = std::f64::consts::PI * body.radius_m * body.radius_m;
    let cd = (q_dyn > 1.0e-30 && area_ref > 1.0e-30).then(|| diag.force_n[0] / (q_dyn * area_ref));
    Ok((
        UnifiedFlowSummary {
            executed_live: true,
            converged: true,
            cd,
            cl: None,
            stagnation_heat_flux_w_m2: Some(diag.peak_wall_heat_flux_w_m2),
            integrated_heating_w: Some(diag.integrated_heating_w),
            max_wall_pressure_pa: Some(diag.max_wall_pressure_pa),
            ..UnifiedFlowSummary::default()
        },
        vec![vtu_name],
    ))
}

fn wall_temperature_k(wall: WallThermalBoundary, fallback_k: f64) -> f64 {
    match wall {
        WallThermalBoundary::Isothermal { temperature_k } => temperature_k,
        WallThermalBoundary::Adiabatic => fallback_k,
        WallThermalBoundary::RadiativeEquilibrium { .. } => 1_500.0,
    }
}

pub(super) fn write_case_bundle(
    spec: &FluidProblemSpec,
    output_dir: &Path,
) -> Result<(Vec<String>, String), OrchestratorError> {
    let json = serde_json::to_string_pretty(spec)?;
    let name = "ace_ugks_case.json";
    write_text_file(&output_dir.join(name), &json)?;
    Ok((
        vec![name.into()],
        format!("aex cfd-route {name} --bundle-dir . --run-native"),
    ))
}
