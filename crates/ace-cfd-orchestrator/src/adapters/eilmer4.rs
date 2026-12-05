use std::path::Path;

use super::write_text_file;
use crate::{
    FluidProblemSpec, GasCompositionKind, OrchestratorError, RegimeClassification,
    WallThermalBoundary,
};

pub(super) fn write_case_bundle(
    spec: &FluidProblemSpec,
    regime: &RegimeClassification,
    output_dir: &Path,
) -> Result<(Vec<String>, String), OrchestratorError> {
    let f = &spec.freestream;
    let gas_file = match (spec.freestream.gas, regime.thermal_non_equilibrium_likely) {
        (GasCompositionKind::MarsCo2 | GasCompositionKind::VenusCo2, true) => "mars-5-2T.lua",
        (GasCompositionKind::MarsCo2 | GasCompositionKind::VenusCo2, false) => "ideal-co2.lua",
        (_, true) => "air-5-2T.lua",
        _ => "ideal-air-gas-model.lua",
    };
    let wall_t = match spec.wall {
        WallThermalBoundary::Isothermal { temperature_k } => temperature_k,
        WallThermalBoundary::Adiabatic => f.temperature_k,
        WallThermalBoundary::RadiativeEquilibrium { .. } => 1_600.0,
    };
    let lua = format!(
        "-- Eilmer4 configuration emitted by ace-cfd-orchestrator\n\
         config.title = \"{name}\"\n\
         config.dimensions = 2\n\
         config.viscous = true\n\
         setGasModel('{gas_file}')\n\
         inflow = FlowState:new{{p={pres:.6e}, T={temp:.4}, velx={vel:.6}}}\n\
         wall_T = {wall_t:.2}\n\
         -- Re = {re:.4e}, Mach = {mach:.4}\n",
        name = spec.name,
        pres = f.pressure_pa,
        temp = f.temperature_k,
        vel = f.speed_m_s,
        re = regime.metrics.reynolds,
        mach = regime.metrics.mach,
    );
    write_text_file(&output_dir.join("config.lua"), &lua)?;
    let cmd = format!(
        "prep-gas {gas_file} gas-model.lua && e4shared --prep --job=config && e4shared --run --job=config && e4shared --post --job=config --vtk-xml"
    );
    Ok((vec!["config.lua".into()], cmd))
}
