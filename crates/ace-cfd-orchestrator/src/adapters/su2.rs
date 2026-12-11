use std::path::Path;

use super::write_text_file;
use crate::{
    FlowRegimeClass, FluidProblemSpec, GasCompositionKind, GeometrySpec, OrchestratorError,
    RegimeClassification, WallThermalBoundary,
};

pub(super) fn write_case_bundle(
    spec: &FluidProblemSpec,
    regime: &RegimeClassification,
    output_dir: &Path,
) -> Result<(Vec<String>, String), OrchestratorError> {
    let solver = match regime.class {
        FlowRegimeClass::CreepingFlappingLowRe | FlowRegimeClass::IncompressibleSubsonic => {
            "INC_RANS"
        }
        FlowRegimeClass::HypersonicHighEnthalpyReentry => "NEMO_NAVIER_STOKES",
        _ => "RANS",
    };
    let gas_model = match (regime.class, spec.freestream.gas) {
        (FlowRegimeClass::HypersonicHighEnthalpyReentry, GasCompositionKind::MarsCo2) => {
            "GAS_MODEL= MARS-5\nGAS_COMPONENTS= CO2, CO, O2, C, O\n"
        }
        (FlowRegimeClass::HypersonicHighEnthalpyReentry, _) => {
            "GAS_MODEL= AIR-5\nGAS_COMPONENTS= N2, O2, NO, N, O\n"
        }
        _ => "FLUID_MODEL= STANDARD_AIR\n",
    };
    let aoa_deg = match spec.geometry {
        GeometrySpec::WingSection {
            angle_of_attack_deg,
            ..
        }
        | GeometrySpec::FullVehicle {
            angle_of_attack_deg,
            ..
        }
        | GeometrySpec::BluntCapsule {
            angle_of_attack_deg,
            ..
        } => angle_of_attack_deg,
        _ => 0.0,
    };
    let thermal = match spec.wall {
        WallThermalBoundary::Isothermal { temperature_k } => {
            format!("MARKER_ISOTHERMAL= ( wall, {temperature_k:.2} )\n")
        }
        WallThermalBoundary::Adiabatic | WallThermalBoundary::RadiativeEquilibrium { .. } => {
            "MARKER_HEATFLUX= ( wall, 0.0 )\n".to_owned()
        }
    };
    let scale_resolving = if spec.physics.unsteady && regime.metrics.reynolds >= 1.0e5 {
        "TIME_DOMAIN= YES\nTIME_MARCHING= DUAL_TIME_STEPPING-2ND_ORDER\nHYBRID_RANSLES= SA_DDES\nDES_CONST= 0.65\n"
    } else {
        ""
    };
    let f = &spec.freestream;
    let l_ref = spec.geometry.characteristic_length_m();
    let cfg = format!(
        "% SU2 configuration emitted by ace-cfd-orchestrator\n\
         % FREE_SOFTWARE_POLICY: SU2 (LGPL-2.1-or-later) built WITHOUT non-free ParMETIS (use METIS/PT-Scotch)\n\
         SOLVER= {solver}\n\
         KIND_TURB_MODEL= {turb}\n\
         {scale_resolving}\
         {gas_model}\
         MACH_NUMBER= {mach:.6}\n\
         AOA= {aoa_deg:.4}\n\
         FREESTREAM_TEMPERATURE= {temp:.4}\n\
         FREESTREAM_PRESSURE= {pres:.6e}\n\
         FREESTREAM_DENSITY= {dens:.6e}\n\
         REYNOLDS_NUMBER= {re:.6e}\n\
         REYNOLDS_LENGTH= {l_ref:.6}\n\
         {thermal}\
         OUTPUT_FILES= ( RESTART, PARAVIEW, SURFACE_PARAVIEW )\n\
         VOLUME_FILENAME= {name}_flow\n\
         SURFACE_FILENAME= {name}_surface\n",
        turb = if regime.metrics.reynolds < 1.0e4 {
            "NONE"
        } else {
            "SST"
        },
        mach = regime.metrics.mach,
        temp = f.temperature_k,
        pres = f.pressure_pa,
        dens = f.density_kg_m3,
        re = regime.metrics.reynolds,
        name = spec.name,
    );
    let path = output_dir.join("su2_case.cfg");
    write_text_file(&path, &cfg)?;
    let cmd = "SU2_CFD su2_case.cfg  # or OCI (no-ParMETIS build): podman run --rm -v \"$PWD:/work\" -w /work su2code/su2:8.1.0 SU2_CFD su2_case.cfg".to_owned();
    Ok((vec!["su2_case.cfg".into()], cmd))
}
