//! CFD-to-ROM assimilation bridging high-fidelity `ace-cfd` RDE / isolator runs
//! into `mbd-systems::propulsion::RdeRbccSpec` conceptual & trajectory parameters.

use ace_cfd::ugkwp3d::RdeDiagnostics;
use mbd_systems::propulsion::RdeRbccSpec;

/// Assimilated RDE & isolator calibration parameters extracted from native `ace-cfd` runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RdeCfdCalibration {
    /// Calibrated Kaemming–Paxson Equivalent Available Pressure gain coefficient.
    pub eap_gain_coeff: f64,
    /// Calibrated Waltrup–Billig isolator unstart margin multiplier.
    pub isolator_unstart_factor: f64,
    /// Calibrated convective wall Stanton number.
    pub wall_stanton: f64,
    /// Raw CFD-observed exit-available total-pressure gain ratio.
    pub observed_eap_gain: f64,
    /// Raw CFD-observed detonation wave propagation speed in m/s.
    pub observed_wave_speed_m_s: f64,
    /// Whether the CFD isolator domain experienced unstart expulsion.
    pub inlet_unstarted: bool,
}

impl RdeCfdCalibration {
    /// Assimilates time-accurate reactive CFD diagnostics (`RdeDiagnostics`) into bounded
    /// updates for `eap_gain_coeff`, `isolator_unstart_factor`, and `wall_stanton`.
    pub fn assimilate(
        baseline: &RdeRbccSpec,
        diag: &RdeDiagnostics,
        reference_wall_delta_h_j_kg: f64,
        reference_mass_flux_kg_m2_s: f64,
    ) -> Self {
        let obs_eap = if diag.eap_gain_ratio.is_finite() && diag.eap_gain_ratio > 0.1 {
            diag.eap_gain_ratio
        } else {
            1.0 + baseline.combustor.eap_gain_coeff
        };
        let eap_gain_coeff = (obs_eap - 1.0).clamp(0.05, 1.85);

        let denom = (reference_mass_flux_kg_m2_s * reference_wall_delta_h_j_kg).max(1.0e5);
        let cfd_st = (diag.peak_wall_heat_flux_w_m2 / denom).clamp(5.0e-4, 1.5e-2);
        let wall_stanton = if diag.peak_wall_heat_flux_w_m2 > 1.0 {
            0.5 * baseline.combustor.wall_stanton + 0.5 * cfd_st
        } else {
            baseline.combustor.wall_stanton
        };

        let isolator_unstart_factor = if diag.inlet_unstarted {
            (baseline.combustor.isolator_unstart_factor * 0.72).clamp(0.4, 1.5)
        } else {
            (baseline.combustor.isolator_unstart_factor * 1.04).clamp(0.6, 1.5)
        };

        Self {
            eap_gain_coeff,
            isolator_unstart_factor,
            wall_stanton,
            observed_eap_gain: obs_eap,
            observed_wave_speed_m_s: diag.detonation_wave_speed_m_s,
            inlet_unstarted: diag.inlet_unstarted,
        }
    }

    /// Applies this CFD calibration onto a baseline `RdeRbccSpec`.
    pub fn apply_to_spec(&self, baseline: &RdeRbccSpec) -> RdeRbccSpec {
        let mut updated = *baseline;
        updated.combustor.eap_gain_coeff = self.eap_gain_coeff;
        updated.combustor.isolator_unstart_factor = self.isolator_unstart_factor;
        updated.combustor.wall_stanton = self.wall_stanton;
        updated
    }
}
