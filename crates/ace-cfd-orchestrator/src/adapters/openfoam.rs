use std::path::Path;

use super::write_text_file;
use crate::{
    FlowRegimeClass, FluidProblemSpec, OrchestratorError, RegimeClassification, WallThermalBoundary,
};

pub(super) fn write_case_bundle(
    spec: &FluidProblemSpec,
    regime: &RegimeClassification,
    output_dir: &Path,
) -> Result<(Vec<String>, String), OrchestratorError> {
    let f = &spec.freestream;
    let is_detonation = spec.physics.reactive_detonation
        || matches!(
            spec.geometry,
            crate::GeometrySpec::AnnularRde2DUnwrapped { .. }
                | crate::GeometrySpec::AnnularRde3D { .. }
                | crate::GeometrySpec::InletIsolatorRdeCoupled { .. }
        );
    let application = if is_detonation {
        "detonationFoam"
    } else if spec.physics.unsteady || spec.physics.fsi_coupled {
        "pimpleFoam"
    } else if regime.compressible {
        "rhoCentralFoam"
    } else {
        "simpleFoam"
    };
    let end_time = if is_detonation {
        "2.0e-3"
    } else if spec.physics.unsteady {
        "1.0"
    } else {
        "1000"
    };
    let delta_t = if is_detonation {
        "1e-7"
    } else if spec.physics.unsteady {
        "1e-4"
    } else {
        "1"
    };
    let control_dict = format!(
        "FoamFile {{ version 2.0; format ascii; class dictionary; object controlDict; }}\n\
         application {application};\n\
         startFrom startTime;\n\
         startTime 0;\n\
         stopAt endTime;\n\
         endTime {end_time};\n\
         deltaT {delta_t};\n\
         writeControl timeStep;\n\
         writeInterval 50;\n"
    );
    let nu = f.viscosity_pa_s / f.density_kg_m3;
    let transport = format!(
        "FoamFile {{ version 2.0; format ascii; class dictionary; object transportProperties; }}\n\
         transportModel Newtonian;\n\
         nu [0 2 -1 0 0 0 0] {nu:.6e};\n"
    );
    let u_init = format!(
        "FoamFile {{ version 2.0; format ascii; class volVectorField; object U; }}\n\
         dimensions [0 1 -1 0 0 0 0];\n\
         internalField uniform ({:.6} 0 0);\n\
         boundaryField {{ inlet {{ type fixedValue; value uniform ({:.6} 0 0); }} wall {{ type noSlip; }} }}\n",
        f.speed_m_s, f.speed_m_s
    );
    let wall_temp_bc = match spec.wall {
        WallThermalBoundary::Isothermal { temperature_k } => {
            format!("wall {{ type fixedValue; value uniform {temperature_k:.2}; }}")
        }
        _ => "wall { type zeroGradient; }".to_owned(),
    };
    let t_init = format!(
        "FoamFile {{ version 2.0; format ascii; class volScalarField; object T; }}\n\
         dimensions [0 0 0 1 0 0 0];\n\
         internalField uniform {:.2};\n\
         boundaryField {{ inlet {{ type fixedValue; value uniform {:.2}; }} {wall_temp_bc} }}\n",
        f.temperature_k, f.temperature_k
    );
    let decompose_dict = "FoamFile { version 2.0; format ascii; class dictionary; object decomposeParDict; }\n\
         numberOfSubdomains 4;\n\
         method scotch;\n";
    write_text_file(&output_dir.join("system/controlDict"), &control_dict)?;
    write_text_file(&output_dir.join("system/decomposeParDict"), decompose_dict)?;
    write_text_file(&output_dir.join("constant/transportProperties"), &transport)?;
    write_text_file(&output_dir.join("0/U"), &u_init)?;
    write_text_file(&output_dir.join("0/T"), &t_init)?;
    let mut files = vec![
        "system/controlDict".into(),
        "system/decomposeParDict".into(),
        "constant/transportProperties".into(),
        "0/U".into(),
        "0/T".into(),
    ];
    if spec.physics.unsteady && regime.metrics.reynolds >= 1.0e5 {
        let turb_props = "FoamFile { version 2.0; format ascii; class dictionary; object turbulenceProperties; }\n\
             simulationType LES;\n\
             LES\n\
             {\n\
                 LESModel kOmegaSSTIDDES;\n\
                 turbulence on;\n\
                 printCoeffs on;\n\
                 delta cubeRootVol;\n\
             }\n";
        write_text_file(
            &output_dir.join("constant/turbulenceProperties"),
            turb_props,
        )?;
        files.push("constant/turbulenceProperties".into());
    }
    if spec.physics.fsi_coupled || matches!(regime.class, FlowRegimeClass::CreepingFlappingLowRe) {
        let precice = "<precice-configuration>\n\
  <solver-interface dimensions=\"3\">\n\
    <data:vector name=\"Force\"/>\n\
    <data:vector name=\"Displacement\"/>\n\
    <participant name=\"Fluid\"/>\n\
    <participant name=\"Solid\"/>\n\
  </solver-interface>\n\
</precice-configuration>\n";
        write_text_file(&output_dir.join("precice-config.xml"), precice)?;
        files.push("precice-config.xml".into());
    }
    if is_detonation {
        let chem = "FoamFile { version 2.0; format ascii; class dictionary; object chemistryProperties; }\n\
             chemistryType { solver ode; method seulex; }\n\
             chemistry on;\n\
             loadBalancing on;\n";
        let amr = "FoamFile { version 2.0; format ascii; class dictionary; object dynamicMeshDict; }\n\
             dynamicFvMesh dynamicRefineFvMesh;\n\
             refineInterval 2;\n\
             field p;\n\
             maxRefinement 3;\n";
        let thermo = "FoamFile { version 2.0; format ascii; class dictionary; object thermophysicalProperties; }\n\
             thermoType { type hePsiThermo; mixture reactingMixture; transport sutherland; thermo janaf; equationOfState perfectGas; specie specie; energy sensibleEnthalpy; }\n";
        write_text_file(&output_dir.join("constant/chemistryProperties"), chem)?;
        write_text_file(&output_dir.join("constant/dynamicMeshDict"), amr)?;
        write_text_file(
            &output_dir.join("constant/thermophysicalProperties"),
            thermo,
        )?;
        files.push("constant/chemistryProperties".into());
        files.push("constant/dynamicMeshDict".into());
        files.push("constant/thermophysicalProperties".into());
    }
    Ok((files, format!("{application} -case . && foamToVTK")))
}
