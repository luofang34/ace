use std::path::Path;

use super::write_text_file;
use crate::{FluidProblemSpec, GasCompositionKind, OrchestratorError, RegimeClassification};

pub(super) fn write_case_bundle(
    spec: &FluidProblemSpec,
    regime: &RegimeClassification,
    output_dir: &Path,
) -> Result<(Vec<String>, String), OrchestratorError> {
    let f = &spec.freestream;
    let (species, mixture_cmd) = match f.gas {
        GasCompositionKind::EarthVleo => (
            "O N2 O2",
            "mixture air O N2 O2 O frac 0.80 N2 frac 0.19 O2 frac 0.01",
        ),
        GasCompositionKind::MarsCo2 | GasCompositionKind::VenusCo2 => {
            ("CO2 N2", "mixture mars CO2 N2 CO2 frac 0.96 N2 frac 0.04")
        }
        GasCompositionKind::TitanN2Ch4 => {
            ("N2 CH4", "mixture titan N2 CH4 N2 frac 0.95 CH4 frac 0.05")
        }
        GasCompositionKind::JupiterH2He => {
            ("H2 He", "mixture jupiter H2 He H2 frac 0.90 He frac 0.10")
        }
        GasCompositionKind::EarthAir => ("N2 O2", "mixture air N2 O2 N2 frac 0.79 O2 frac 0.21"),
    };
    let n_num = f.pressure_pa / (1.380_649e-23 * f.temperature_k);
    let deck = format!(
        "# SPARTA DSMC deck emitted by ace-cfd-orchestrator (Kn={kn:.3e})\n\
         seed 12345\n\
         dimension 3\n\
         global nrho {n_num:.6e} fnum 1.0e14\n\
         species air.species {species}\n\
         {mixture_cmd}\n\
         global temp {temp:.2}\n\
         fix in emit/face mix air xlo\n\
         run 2000\n",
        kn = regime.metrics.knudsen,
        temp = f.temperature_k,
    );
    write_text_file(&output_dir.join("in.sparta"), &deck)?;
    Ok((vec!["in.sparta".into()], "spa_mpi < in.sparta".into()))
}
