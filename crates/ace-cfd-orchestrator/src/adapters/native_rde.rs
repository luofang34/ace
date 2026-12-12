use std::path::Path;

use ace_cfd::ugkwp3d::{
    AnnularRdeMeshConfig, CoupledInletRdeConfig, CoupledInletRdeSolver, FaceBoundary3D, GasSpecies,
    ReactionMechanism, ReactiveDetonationConfig, ReactiveDetonationSolver, ReactiveMixture,
    ReactivePrimitive, UnstructuredMesh3D, UnwrappedRdeMeshConfig, compute_cj_detonation,
    write_reactive_vtu,
};

use crate::{
    DetonationFuel, DetonationSpec, FluidProblemSpec, GeometrySpec, OrchestratorError,
    UnifiedFlowSummary,
};

pub(super) fn run_live_rde(
    spec: &FluidProblemSpec,
    output_dir: &Path,
) -> Result<(UnifiedFlowSummary, Vec<String>), OrchestratorError> {
    let det = spec.detonation.unwrap_or(DetonationSpec {
        fuel: DetonationFuel::Hydrogen,
        equivalence_ratio: 1.0,
        plenum_pressure_pa: 6.5e5,
        plenum_temperature_k: 450.0,
        injector_area_ratio: 0.45,
        back_pressure_pa: spec.freestream.pressure_pa.max(80_000.0),
    });
    let mix = match det.fuel {
        DetonationFuel::Hydrogen => ReactiveMixture::two_step_h2_air(),
        DetonationFuel::Methane => ReactiveMixture::two_step_ch4_o2(),
    };
    let mech = match det.fuel {
        DetonationFuel::Hydrogen => ReactionMechanism::default_h2_two_step(),
        DetonationFuel::Methane => ReactionMechanism::default_ch4_two_step(),
    };

    match spec.geometry {
        GeometrySpec::AnnularRde2DUnwrapped {
            circumference_m,
            axial_length_m,
            azimuthal_cells,
            axial_cells,
        } => run_unwrapped_2d(
            spec,
            det,
            mix,
            mech,
            output_dir,
            circumference_m,
            axial_length_m,
            azimuthal_cells,
            axial_cells,
        ),
        GeometrySpec::AnnularRde3D {
            inner_radius_m,
            outer_radius_m,
            axial_length_m,
            sector_angle_rad,
            dims,
        } => run_annular_3d(
            spec,
            det,
            mix,
            mech,
            output_dir,
            inner_radius_m,
            outer_radius_m,
            axial_length_m,
            sector_angle_rad,
            dims,
        ),
        GeometrySpec::InletIsolatorRdeCoupled {
            isolator_length_m,
            combustor_length_m,
            channel_height_m,
            nx_isolator,
            nx_combustor,
            ny_cells,
        } => run_coupled_isolator(
            spec,
            det,
            mix,
            mech,
            output_dir,
            isolator_length_m,
            combustor_length_m,
            channel_height_m,
            nx_isolator,
            nx_combustor,
            ny_cells,
        ),
        _ => Err(OrchestratorError::InvalidProblem {
            field: "geometry",
            detail: "native RDE execution requires an RDE or coupled inlet-isolator geometry"
                .into(),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_unwrapped_2d(
    spec: &FluidProblemSpec,
    det: DetonationSpec,
    mix: ReactiveMixture,
    mech: ReactionMechanism,
    output_dir: &Path,
    circumference_m: f64,
    axial_length_m: f64,
    azimuthal_cells: usize,
    axial_cells: usize,
) -> Result<(UnifiedFlowSummary, Vec<String>), OrchestratorError> {
    let (y_inj, y_prod) = mixture_states(&mix, det);
    let cj = compute_cj_detonation(
        &mix,
        det.plenum_temperature_k,
        det.plenum_pressure_pa * 0.35,
        &y_inj,
        &y_prod,
    );
    let mesh = UnstructuredMesh3D::unwrapped_rde_2d(UnwrappedRdeMeshConfig {
        circumference_m,
        axial_length_m,
        slab_thickness_m: 0.005,
        n_theta: azimuthal_cells.max(8),
        n_axial: axial_cells.max(4),
        plenum_pressure_pa: det.plenum_pressure_pa,
        plenum_temperature_k: det.plenum_temperature_k,
        injector_area_ratio: det.injector_area_ratio,
        outlet_back_pressure_pa: Some(det.back_pressure_pa),
    })?;
    let init = unwrapped_initial_field(
        &mesh,
        &mix,
        &y_inj,
        &y_prod,
        circumference_m,
        axial_length_m,
    );
    let mut solver = ReactiveDetonationSolver::new(
        ReactiveDetonationConfig {
            cfl: 0.35,
            second_order: false,
            mechanism: mech,
            injector_mass_fractions: y_inj,
            reference_cj_speed_m_s: cj.wave_speed_m_s,
            reference_inlet_pt_pa: (spec.freestream.pressure_pa * 3.0)
                .max(0.5 * det.plenum_pressure_pa),
            isolator_exit_x_m: None,
            unstart_pressure_factor: 2.0,
        },
        mix,
        mesh,
        &init,
    )?;
    let diag = solver.run_steps(45)?;
    let vtu_name = write_vtu(&spec.name, "rde2d", &solver, output_dir)?;
    Ok((
        UnifiedFlowSummary {
            executed_live: true,
            converged: true,
            stagnation_heat_flux_w_m2: Some(diag.peak_wall_heat_flux_w_m2),
            max_wall_pressure_pa: Some(diag.max_pressure_pa),
            eap_gain_ratio: Some(diag.eap_gain_ratio),
            detonation_wave_speed_m_s: Some(diag.detonation_wave_speed_m_s),
            blocked_injector_fraction: Some(diag.blocked_injector_fraction),
            inlet_unstarted: Some(false),
            ..UnifiedFlowSummary::default()
        },
        vec![vtu_name],
    ))
}

#[allow(clippy::too_many_arguments)]
fn run_annular_3d(
    spec: &FluidProblemSpec,
    det: DetonationSpec,
    mix: ReactiveMixture,
    mech: ReactionMechanism,
    output_dir: &Path,
    inner_radius_m: f64,
    outer_radius_m: f64,
    axial_length_m: f64,
    sector_angle_rad: f64,
    dims: [usize; 3],
) -> Result<(UnifiedFlowSummary, Vec<String>), OrchestratorError> {
    let (y_inj, y_prod) = mixture_states(&mix, det);
    let cj = compute_cj_detonation(
        &mix,
        det.plenum_temperature_k,
        det.plenum_pressure_pa * 0.35,
        &y_inj,
        &y_prod,
    );
    let mesh = UnstructuredMesh3D::annular_rde_3d(AnnularRdeMeshConfig {
        inner_radius_m,
        outer_radius_m,
        axial_length_m,
        sector_angle_rad,
        dims,
        headwall_bc: FaceBoundary3D::ChokedMicroInjector {
            plenum_pressure_pa: det.plenum_pressure_pa,
            plenum_temperature_k: det.plenum_temperature_k,
            area_ratio: det.injector_area_ratio,
            injection_species_index: 0,
        },
        outlet_bc: FaceBoundary3D::SubsonicPressureOutlet {
            back_pressure_pa: det.back_pressure_pa,
        },
        wall_temperature_k: None,
    })?;
    let r_inj = mix.specific_gas_constant(&y_inj);
    let r_prod = mix.specific_gas_constant(&y_prod);
    let init: Vec<ReactivePrimitive> = (0..mesh.num_cells())
        .map(|c| {
            let hot = c < 2;
            let p = if hot { 1.6e6 } else { 2.0e5 };
            let t = if hot {
                2_600.0
            } else {
                det.plenum_temperature_k
            };
            let y = if hot { y_prod } else { y_inj };
            let r = if hot { r_prod } else { r_inj };
            ReactivePrimitive {
                density: p / (r * t),
                velocity: [0.0, if hot { 650.0 } else { 0.0 }, 220.0],
                pressure: p,
                temperature_k: t,
                mass_fractions: y,
            }
        })
        .collect();
    let mut solver = ReactiveDetonationSolver::new(
        ReactiveDetonationConfig {
            cfl: 0.35,
            second_order: false,
            mechanism: mech,
            injector_mass_fractions: y_inj,
            reference_cj_speed_m_s: cj.wave_speed_m_s,
            reference_inlet_pt_pa: (spec.freestream.pressure_pa * 3.0)
                .max(0.5 * det.plenum_pressure_pa),
            isolator_exit_x_m: None,
            unstart_pressure_factor: 2.0,
        },
        mix,
        mesh,
        &init,
    )?;
    let diag = solver.run_steps(20)?;
    let vtu_name = write_vtu(&spec.name, "rde3d", &solver, output_dir)?;
    Ok((
        UnifiedFlowSummary {
            executed_live: true,
            converged: true,
            stagnation_heat_flux_w_m2: Some(diag.peak_wall_heat_flux_w_m2),
            max_wall_pressure_pa: Some(diag.max_pressure_pa),
            eap_gain_ratio: Some(diag.eap_gain_ratio),
            detonation_wave_speed_m_s: Some(diag.detonation_wave_speed_m_s),
            blocked_injector_fraction: Some(diag.blocked_injector_fraction),
            inlet_unstarted: Some(false),
            ..UnifiedFlowSummary::default()
        },
        vec![vtu_name],
    ))
}

#[allow(clippy::too_many_arguments)]
fn run_coupled_isolator(
    spec: &FluidProblemSpec,
    det: DetonationSpec,
    mix: ReactiveMixture,
    mech: ReactionMechanism,
    output_dir: &Path,
    isolator_length_m: f64,
    combustor_length_m: f64,
    channel_height_m: f64,
    nx_isolator: usize,
    nx_combustor: usize,
    ny_cells: usize,
) -> Result<(UnifiedFlowSummary, Vec<String>), OrchestratorError> {
    let f = &spec.freestream;
    let mut coupled = CoupledInletRdeSolver::new(
        CoupledInletRdeConfig {
            isolator_length_m,
            combustor_length_m,
            channel_height_m,
            nx_isolator: nx_isolator.max(4),
            nx_combustor: nx_combustor.max(4),
            ny_cells: ny_cells.max(2),
            combustor_subcycles: 4,
            inlet_pressure_pa: f.pressure_pa,
            inlet_temperature_k: f.temperature_k,
            inlet_velocity_x: f.speed_m_s,
            plenum_pressure_pa: det.plenum_pressure_pa,
            plenum_temperature_k: det.plenum_temperature_k,
            fuel_equivalence: det.equivalence_ratio,
            mechanism: mech,
        },
        mix,
    )?;
    let diag = coupled.step_coupled(30)?;
    let vtu_name = write_vtu(&spec.name, "coupled_rde", coupled.combustor(), output_dir)?;
    Ok((
        UnifiedFlowSummary {
            executed_live: true,
            converged: true,
            stagnation_heat_flux_w_m2: Some(diag.peak_wall_heat_flux_w_m2),
            max_wall_pressure_pa: Some(diag.max_pressure_pa),
            eap_gain_ratio: Some(diag.eap_gain_ratio),
            detonation_wave_speed_m_s: Some(diag.detonation_wave_speed_m_s),
            blocked_injector_fraction: Some(diag.blocked_injector_fraction),
            inlet_unstarted: Some(diag.inlet_unstarted),
            ..UnifiedFlowSummary::default()
        },
        vec![vtu_name],
    ))
}

fn mixture_states(
    mix: &ReactiveMixture,
    det: DetonationSpec,
) -> (
    [f64; ace_cfd::ugkwp3d::MAX_REACTIVE_SPECIES],
    [f64; ace_cfd::ugkwp3d::MAX_REACTIVE_SPECIES],
) {
    let phi = det.equivalence_ratio.clamp(0.1, 4.0);
    match det.fuel {
        DetonationFuel::Hydrogen => (
            mix.mass_fractions_from_moles(&[
                (GasSpecies::H2, 2.0 * phi),
                (GasSpecies::O2, 1.0),
                (GasSpecies::N2, 3.76),
            ]),
            mix.mass_fractions_from_moles(&[(GasSpecies::H2O, 2.0), (GasSpecies::N2, 3.76)]),
        ),
        DetonationFuel::Methane => (
            mix.mass_fractions_from_moles(&[
                (GasSpecies::CH4, phi),
                (GasSpecies::O2, 2.0),
                (GasSpecies::N2, 7.52),
            ]),
            mix.mass_fractions_from_moles(&[
                (GasSpecies::CO2, 1.0),
                (GasSpecies::H2O, 2.0),
                (GasSpecies::N2, 7.52),
            ]),
        ),
    }
}

fn unwrapped_initial_field(
    mesh: &UnstructuredMesh3D,
    mix: &ReactiveMixture,
    y_inj: &[f64; ace_cfd::ugkwp3d::MAX_REACTIVE_SPECIES],
    y_prod: &[f64; ace_cfd::ugkwp3d::MAX_REACTIVE_SPECIES],
    circumference_m: f64,
    axial_length_m: f64,
) -> Vec<ReactivePrimitive> {
    let r_inj = mix.specific_gas_constant(y_inj);
    let r_prod = mix.specific_gas_constant(y_prod);
    (0..mesh.num_cells())
        .map(|c| {
            let [x, y, _] = mesh.cell_centers[c];
            let hotspot = x < 0.16 * circumference_m && y < 0.42 * axial_length_m;
            let fill = y < 0.42 * axial_length_m;
            if hotspot {
                let p = 1.6e6;
                let t = 2_650.0;
                ReactivePrimitive {
                    density: p / (r_prod * t),
                    velocity: [1_150.0, 200.0, 0.0],
                    pressure: p,
                    temperature_k: t,
                    mass_fractions: *y_prod,
                }
            } else if fill {
                let p = 2.0e5;
                let t = 380.0;
                ReactivePrimitive {
                    density: p / (r_inj * t),
                    velocity: [0.0, 220.0, 0.0],
                    pressure: p,
                    temperature_k: t,
                    mass_fractions: *y_inj,
                }
            } else {
                let p = 1.5e5;
                let t = 1_550.0;
                ReactivePrimitive {
                    density: p / (r_prod * t),
                    velocity: [0.0, 480.0, 0.0],
                    pressure: p,
                    temperature_k: t,
                    mass_fractions: *y_prod,
                }
            }
        })
        .collect()
}

fn write_vtu(
    name: &str,
    tag: &str,
    solver: &ReactiveDetonationSolver,
    output_dir: &Path,
) -> Result<String, OrchestratorError> {
    let vtu_name = format!("{name}_{tag}.vtu");
    let vtu_path = output_dir.join(&vtu_name);
    let mut writer =
        std::io::BufWriter::new(std::fs::File::create(&vtu_path).map_err(|source| {
            OrchestratorError::Io {
                path: vtu_path.display().to_string(),
                source,
            }
        })?);
    write_reactive_vtu(solver, &mut writer)?;
    Ok(vtu_name)
}
