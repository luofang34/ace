use crate::CfdError;

const GL4_NODES: [f64; 4] = [
    -0.861_136_311_594_052_6,
    -0.339_981_043_584_856_26,
    0.339_981_043_584_856_26,
    0.861_136_311_594_052_6,
];

const GL4_WEIGHTS: [f64; 4] = [
    0.347_854_845_137_453_85,
    0.652_145_154_862_546_1,
    0.652_145_154_862_546_1,
    0.347_854_845_137_453_85,
];

/// Discrete velocity quadrature grid on `[-v_max, +v_max]`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VelocityGrid {
    pub velocities: Vec<f64>,
    pub weights: Vec<f64>,
    pub v_max: f64,
}

impl VelocityGrid {
    /// Builds a composite 4-point Gauss-Legendre velocity grid symmetric around `0`.
    pub(crate) fn uniform_gauss_legendre(v_max: f64, panels: usize) -> Result<Self, CfdError> {
        if !v_max.is_finite() || v_max <= 0.0 || panels < 2 || !panels.is_multiple_of(2) {
            return Err(CfdError::Configuration(
                "velocity grid requires positive v_max and even panel count >= 2".into(),
            ));
        }
        let h = 2.0 * v_max / panels as f64;
        let half = 0.5 * h;
        let mut velocities = Vec::with_capacity(panels * 4);
        let mut weights = Vec::with_capacity(panels * 4);
        for p in 0..panels {
            let left = -v_max + p as f64 * h;
            let mid = left + half;
            for (node, w) in GL4_NODES.iter().zip(GL4_WEIGHTS.iter()) {
                velocities.push(mid + half * node);
                weights.push(half * w);
            }
        }
        Ok(Self {
            velocities,
            weights,
            v_max,
        })
    }
}
