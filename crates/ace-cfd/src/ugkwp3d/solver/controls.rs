use crate::CfdError;

use super::super::mesh::UnstructuredMesh3D;
use super::super::octree::adapt::adapt_octree_state;
use super::super::octree::{AmrAdaptReport, BodySdf3D, SolutionAmrConfig};
use super::super::reconstruct::{Reconstruction3D, compute_reconstruction};
use super::super::thermo::{Conserved3D, PlanetaryGas, Primitive3D};
use super::super::turbulence::{SaTurbulence3D, TurbulenceModel3D};
use super::diagnostics::{compute_fluid_mass, recover_prims};
use super::{Ugkwp3DConfig, Ugkwp3DDiagnostics, Ugkwp3DSolver};

impl Ugkwp3DSolver {
    /// Initializes the unified 3D solver on `mesh` with per-cell initial primitive states.
    pub fn new(
        config: Ugkwp3DConfig,
        gas: PlanetaryGas,
        freestream: Primitive3D,
        mesh: UnstructuredMesh3D,
        initial: &[Primitive3D],
    ) -> Result<Self, CfdError> {
        gas.validate()?;
        if !config.cfl.is_finite() || config.cfl <= 0.0 || config.cfl > 0.85 {
            return Err(CfdError::Configuration(
                "Ugkwp3DConfig cfl must lie in (0, 0.85]".into(),
            ));
        }
        if initial.len() != mesh.num_cells() {
            return Err(CfdError::Configuration(
                "initial primitive slice length must match mesh.num_cells()".into(),
            ));
        }
        let macros: Vec<Conserved3D> = initial
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let w = gas.conservative(p);
                let _ = gas.primitive(w, i)?;
                Ok(w)
            })
            .collect::<Result<Vec<_>, CfdError>>()?;
        let wave = macros.clone();
        let macros_prev = macros.clone();
        let turbulence = initial_turbulence(&mesh, gas, freestream, config.turbulence_enabled);
        let prims = recover_prims(&macros, gas)?;
        let (mu_eff, eddy_ratio) = turbulence.effective_viscosities(&mesh, gas, &prims, None);
        let total_mass = compute_fluid_mass(&mesh, &macros);
        let last_diag = Ugkwp3DDiagnostics {
            time_s: 0.0,
            steps: 0,
            residual_l2: 1.0,
            active_particles: 0,
            mean_wave_fraction: 1.0,
            total_mass,
            force_n: [0.0; 3],
            integrated_heating_w: 0.0,
            peak_wall_heat_flux_w_m2: 0.0,
            max_wall_pressure_pa: freestream.pressure,
        };
        Ok(Self {
            config,
            gas,
            freestream,
            mesh,
            macros,
            macros_prev,
            wave,
            particles: Vec::new(),
            turbulence,
            mu_eff,
            eddy_ratio,
            time_s: 0.0,
            steps: 0,
            last_diag,
        })
    }

    /// Selects the turbulence, DDES, or WMLES-Vreman closure on an initialized solver.
    pub fn with_turbulence_model(mut self, model: TurbulenceModel3D) -> Self {
        self.set_turbulence_model(model);
        self
    }

    /// Switches the active turbulence closure (`Laminar`, `SA-RANS`, `SA-DDES`, or `WMLES-Vreman`).
    pub fn set_turbulence_model(&mut self, model: TurbulenceModel3D) {
        self.turbulence = SaTurbulence3D::new(&self.mesh, self.gas, self.freestream, model);
        if let Ok(prims) = recover_prims(&self.macros, self.gas) {
            let rec = if matches!(model, TurbulenceModel3D::WmlesVreman { .. }) {
                Some(compute_reconstruction(
                    &self.mesh,
                    self.gas,
                    &self.macros,
                    &prims,
                    self.freestream,
                    false,
                ))
            } else {
                None
            };
            let (mu_eff, eddy_ratio) =
                self.turbulence
                    .effective_viscosities(&self.mesh, self.gas, &prims, rec.as_ref());
            self.mu_eff = mu_eff;
            self.eddy_ratio = eddy_ratio;
        }
    }

    /// Returns the currently active turbulence / SGS model variant.
    pub fn turbulence_model(&self) -> TurbulenceModel3D {
        self.turbulence.model
    }

    /// Borrows the current per-cell eddy/SGS viscosity ratio $\mu_t / \mu_{\text{lam}}$.
    pub fn eddy_viscosity_ratio(&self) -> &[f64] {
        &self.eddy_ratio
    }

    /// Borrows the latest Spalart (2006) DDES shielding factor $f_d \in [0, 1]$ per cell.
    pub fn ddes_shielding(&self) -> &[f64] {
        &self.turbulence.ddes_fd
    }

    pub(super) fn refresh_viscosities(
        &mut self,
        prims: &[Primitive3D],
        rec: Option<&Reconstruction3D>,
    ) {
        let (mu_eff, eddy_ratio) = self
            .turbulence
            .effective_viscosities(&self.mesh, self.gas, prims, rec);
        self.mu_eff = mu_eff;
        self.eddy_ratio = eddy_ratio;
    }

    /// Adapts an octree mesh dynamically using solution indicators (vorticity, Q-criterion,
    /// density/pressure gradients, shock sensor) with strictly conservative field transfer.
    pub fn adapt_octree(
        &mut self,
        criteria: &SolutionAmrConfig,
        body: Option<&dyn BodySdf3D>,
    ) -> Result<AmrAdaptReport, CfdError> {
        self.apply_ibm_ghosts(body);
        let prims = recover_prims(&self.macros, self.gas)?;
        let rec = compute_reconstruction(
            &self.mesh,
            self.gas,
            &self.macros,
            &prims,
            self.freestream,
            false,
        );
        let adapted = adapt_octree_state(
            &self.mesh,
            self.gas,
            self.freestream,
            &prims,
            &self.macros,
            &self.macros_prev,
            &self.wave,
            &self.turbulence.nu_tilde,
            &rec,
            &mut self.particles,
            criteria,
            body.map(|b| (b, self.time_s)),
        )?;
        self.mesh = adapted.mesh;
        self.macros = adapted.macros;
        self.macros_prev = adapted.macros_prev;
        self.wave = adapted.wave;
        self.turbulence.nu_tilde = adapted.nu_tilde;
        self.turbulence.ddes_fd = vec![0.0; self.mesh.num_cells()];
        let new_prims = recover_prims(&self.macros, self.gas)?;
        let new_rec = if matches!(self.turbulence.model, TurbulenceModel3D::WmlesVreman { .. }) {
            Some(compute_reconstruction(
                &self.mesh,
                self.gas,
                &self.macros,
                &new_prims,
                self.freestream,
                false,
            ))
        } else {
            None
        };
        self.refresh_viscosities(&new_prims, new_rec.as_ref());
        self.last_diag.total_mass = adapted.report.mass_after_kg;
        Ok(adapted.report)
    }
}

pub(crate) fn initial_turbulence(
    mesh: &super::super::mesh::UnstructuredMesh3D,
    gas: PlanetaryGas,
    freestream: Primitive3D,
    enabled: bool,
) -> SaTurbulence3D {
    let model = if enabled {
        TurbulenceModel3D::SpalartAllmarasRans
    } else {
        TurbulenceModel3D::Laminar
    };
    SaTurbulence3D::new(mesh, gas, freestream, model)
}
