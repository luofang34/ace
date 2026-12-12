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
    let is_detonation = spec.physics.reactive_detonation
        || matches!(
            spec.geometry,
            crate::GeometrySpec::AnnularRde2DUnwrapped { .. }
                | crate::GeometrySpec::AnnularRde3D { .. }
                | crate::GeometrySpec::InletIsolatorRdeCoupled { .. }
        );
    let f = &spec.freestream;
    let gas_file = if is_detonation {
        match spec.detonation.map(|d| d.fuel) {
            Some(crate::DetonationFuel::Methane) => "ch4-o2-6sp.lua",
            _ => "h2-o2-7sp.lua",
        }
    } else {
        match (spec.freestream.gas, regime.thermal_non_equilibrium_likely) {
            (GasCompositionKind::MarsCo2 | GasCompositionKind::VenusCo2, true) => "mars-5-2T.lua",
            (GasCompositionKind::MarsCo2 | GasCompositionKind::VenusCo2, false) => "ideal-co2.lua",
            (_, true) => "air-5-2T.lua",
            _ => "ideal-air-gas-model.lua",
        }
    };
    let wall_t = match spec.wall {
        WallThermalBoundary::Isothermal { temperature_k } => temperature_k,
        WallThermalBoundary::Adiabatic => f.temperature_k,
        WallThermalBoundary::RadiativeEquilibrium { .. } => 1_600.0,
    };
    let reacting_block = if is_detonation {
        "config.reacting = true\n\
         config.reactions_file = 'chem.lua'\n\
         config.reaction_time_delay = 0.0\n\
         -- Multi-block supersonic inlet-isolator-RDE headwall with Lua UDF micro-injector\n"
    } else {
        ""
    };
    let lua = format!(
        "-- Eilmer4 configuration emitted by ace-cfd-orchestrator\n\
         config.title = \"{name}\"\n\
         config.dimensions = 2\n\
         config.viscous = true\n\
         {reacting_block}\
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
    let mut files = vec!["config.lua".into()];
    if is_detonation {
        let det = spec.detonation;
        let p0 = det.map_or(6.5e5, |d| d.plenum_pressure_pa);
        let t0 = det.map_or(450.0, |d| d.plenum_temperature_k);
        let ar = det.map_or(0.45, |d| d.injector_area_ratio);
        let udf = format!(
            "-- Choked micro-injector headwall UDF for Eilmer4 RDE simulations\n\
             local P0_PLENUM = {p0:.6e}\n\
             local T0_PLENUM = {t0:.2}\n\
             local AREA_RATIO = {ar:.4}\n\
             function ghostCells(args)\n\
               local cell = sampleFluidCell(blockId, args.i, args.j, args.k)\n\
               if cell.p >= P0_PLENUM then\n\
                 return {{p=cell.p, T=cell.T, velx=0.0, vely=0.0}}\n\
               end\n\
               return {{p=0.528*P0_PLENUM, T=0.833*T0_PLENUM, vely=AREA_RATIO*900.0}}\n\
             end\n"
        );
        write_text_file(&output_dir.join("udf-inflow.lua"), &udf)?;
        files.push("udf-inflow.lua".into());
    }
    let cmd = format!(
        "prep-gas {gas_file} gas-model.lua && e4shared --prep --job=config && e4shared --run --job=config && e4shared --post --job=config --vtk-xml"
    );
    Ok((files, cmd))
}
