use super::{Convection, FlowOperator, Outflow};
use crate::{IdealGas, Mesh, Primitive};

impl FlowOperator {
    /// Underlying finite-volume mesh.
    pub fn mesh(&self) -> &Mesh {
        &self.mesh
    }

    /// Calorically perfect gas properties.
    pub fn gas(&self) -> IdealGas {
        self.gas
    }

    /// Imposed far-field inflow primitive state.
    pub fn inflow(&self) -> Primitive {
        self.inflow
    }

    /// Imposed isothermal wall temperature in K.
    pub fn wall_temperature(&self) -> f64 {
        self.wall_temperature
    }

    /// Selected convective flux scheme.
    pub fn convection_scheme(&self) -> Convection {
        self.convection
    }

    /// Selected equatorial outlet boundary stencil.
    pub fn outflow(&self) -> Outflow {
        self.outflow
    }
}
