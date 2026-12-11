//! Run an isothermal spherical forebody case from a JSON input file.
use ace_cfd::{
    Convection, FlowOperator, IdealGas, Mesh, Outflow, Primitive, SolverConfig, SphereGrid,
    solve_checkpointed,
};
use serde::Deserialize;
use std::error::Error;
use std::path::Path;
use std::time::Instant;
use tracing::info;

#[path = "sphere/checkpoint.rs"]
mod checkpoint;
#[path = "sphere/vtk.rs"]
mod vtk;

const USAGE: &str = "usage: sphere INPUT.json OUTPUT.json [RESTART.json] \
    [--audit|--diagnose|--faces|--vtk] [--vtk=PREFIX] [--checkpoint=PATH]";

enum RunMode<'a> {
    Solve {
        checkpoint: Option<&'a Path>,
        vtk_prefix: Option<&'a Path>,
    },
    Audit,
    Diagnose,
    Faces,
    Vtk,
}

fn parse_mode<'a>(flags: &'a [String]) -> Result<RunMode<'a>, Box<dyn Error>> {
    let mut checkpoint: Option<&'a Path> = None;
    let mut vtk_prefix: Option<&'a Path> = None;
    let mut special: Option<RunMode<'a>> = None;
    for flag in flags {
        match flag.as_str() {
            "--audit" | "--diagnose" | "--faces" | "--vtk" => {
                if special.is_some() || checkpoint.is_some() || vtk_prefix.is_some() {
                    return Err("conflicting command options".into());
                }
                special = Some(match flag.as_str() {
                    "--audit" => RunMode::Audit,
                    "--diagnose" => RunMode::Diagnose,
                    "--faces" => RunMode::Faces,
                    _ => RunMode::Vtk,
                });
            }
            option => {
                if special.is_some() {
                    return Err("solve options cannot be combined with inspection flags".into());
                }
                if let Some(path) = option
                    .strip_prefix("--checkpoint=")
                    .filter(|p| !p.is_empty())
                {
                    if checkpoint.replace(Path::new(path)).is_some() {
                        return Err("duplicate --checkpoint option".into());
                    }
                } else if let Some(prefix) = option.strip_prefix("--vtk=").filter(|p| !p.is_empty())
                {
                    if vtk_prefix.replace(Path::new(prefix)).is_some() {
                        return Err("duplicate --vtk option".into());
                    }
                } else {
                    return Err(
                        "expected --audit, --diagnose, --faces, --vtk, --vtk=PREFIX or --checkpoint=PATH"
                            .into(),
                    );
                }
            }
        }
    }
    Ok(special.unwrap_or(RunMode::Solve {
        checkpoint,
        vtk_prefix,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    grid: SphereGrid,
    gas: IdealGas,
    inflow: Primitive,
    wall_temperature: f64,
    solver: SolverConfig,
    #[serde(default)]
    convection: Convection,
    #[serde(default)]
    outflow: Outflow,
    #[serde(default)]
    mesh_vertices: Option<Vec<[f64; 3]>>,
    #[serde(default)]
    curved_geometry: bool,
}

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let arguments: Vec<String> = std::env::args().collect();
    let input = arguments.get(1).ok_or(USAGE)?;
    let output = arguments.get(2).ok_or(USAGE)?;
    let rest = arguments.get(3..).unwrap_or(&[]);
    let (restart, flags) = match rest.split_first() {
        Some((first, tail)) if !first.starts_with("--") => (Some(Path::new(first)), tail),
        _ => (None, rest),
    };
    if flags.iter().any(|arg| !arg.starts_with("--")) {
        return Err("unexpected command arguments".into());
    }
    run_blocking(
        Path::new(input),
        Path::new(output),
        restart,
        parse_mode(flags)?,
    )
}

fn run_blocking(
    input: &Path,
    output: &Path,
    restart: Option<&Path>,
    mode: RunMode<'_>,
) -> Result<(), Box<dyn Error>> {
    let case: Case = serde_json::from_slice(&std::fs::read(input)?)?;
    let start = Instant::now();
    let mesh_vertices = case
        .mesh_vertices
        .map_or_else(|| case.grid.vertices(), Ok)?;
    let mesh = if case.curved_geometry {
        Mesh::curved_from_vertices(case.grid, &mesh_vertices)?
    } else {
        Mesh::from_vertices(case.grid, &mesh_vertices)?
    };
    let op = FlowOperator::new(mesh, case.gas, case.inflow, case.wall_temperature)?
        .with_convection(case.convection)
        .with_outflow(case.outflow);
    let preparation_seconds = start.elapsed().as_secs_f64();
    let start = Instant::now();
    let saved = restart.map(vtk::load_saved_result).transpose()?;
    let initial = saved.as_ref().map(|entry| entry.solution.state.clone());
    let vtk_vertices = saved
        .as_ref()
        .and_then(|entry| entry.mesh_vertices.as_deref())
        .unwrap_or(&mesh_vertices);
    let (checkpoint, vtk_prefix) = match mode {
        RunMode::Solve {
            checkpoint,
            vtk_prefix,
        } => (checkpoint, vtk_prefix),
        RunMode::Vtk => {
            let state = initial
                .as_deref()
                .ok_or("vtk export requires a saved state")?;
            return vtk::export_vtk_blocking(&op, state, vtk_vertices, output);
        }
        other => {
            let state = initial.ok_or("diagnostics require a saved state")?;
            return audit_blocking(&op, output, &state, other, case.curved_geometry);
        }
    };
    let solution = solve_checkpointed(&op, case.solver, initial, |check, state| {
        info!(
            step = check.step,
            residual = check.residual,
            peak_cell = check.peak_cell,
            heat_change = check.heat_flux_change,
            nose_heat_flux = check.nose_heat_flux,
            integrated_heating = check.integrated_heating,
            "steady convergence"
        );
        if let Some(path) = checkpoint {
            checkpoint::write_blocking(path, check, state)?;
        }
        Ok::<_, checkpoint::CheckpointError>(())
    })?;
    let solve_seconds = start.elapsed().as_secs_f64();
    info!(converged = solution.converged, steps = solution.steps, solve_seconds,
        last_check = ?solution.history.last(), "sphere solve finished");
    if let Some(prefix) = vtk_prefix {
        vtk::export_vtk_blocking(&op, &solution.state, &mesh_vertices, prefix)?;
    }
    let result = serde_json::json!({"preparation_seconds": preparation_seconds,
        "curved_geometry": case.curved_geometry,
        "solve_seconds": solve_seconds, "solution": solution, "mesh_vertices": mesh_vertices});
    std::fs::write(output, serde_json::to_vec_pretty(&result)?)?;
    if !solution.converged {
        return Err("steady and heat-flux convergence criteria were not met".into());
    }
    Ok(())
}

fn audit_blocking(
    op: &FlowOperator,
    output: &Path,
    state: &[ace_cfd::Conserved],
    mode: RunMode<'_>,
    curved_geometry: bool,
) -> Result<(), Box<dyn Error>> {
    let balance = op.energy_balance(state)?;
    let value = if matches!(mode, RunMode::Faces) {
        serde_json::json!({"balance": balance, "faces": op.face_diagnostics(state)?})
    } else if matches!(mode, RunMode::Diagnose) {
        serde_json::json!({"balance": balance, "cells": op.cell_diagnostics(state)?,
            "wall": op.wall_samples(state)?, "curved_geometry": curved_geometry})
    } else {
        serde_json::to_value(&balance)?
    };
    std::fs::write(output, serde_json::to_vec_pretty(&value)?)?;
    info!(?balance, "saved solution energy audit");
    Ok(())
}
