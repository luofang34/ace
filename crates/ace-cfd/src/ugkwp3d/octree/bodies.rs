use core::f64::consts::PI;

use super::super::mesh::FaceBoundary3D;

/// Signed-distance & kinematics contract for immersed 3D/2D bodies inside octree AMR meshes.
pub trait BodySdf3D: Send + Sync {
    /// Signed distance in metres (`<= 0` inside solid, `> 0` in fluid).
    fn signed_distance(&self, p: [f64; 3], time_s: f64) -> f64;

    /// Instantaneous surface velocity `[u, v, w]` in m/s at point `p` and `time_s`.
    fn surface_velocity(&self, _p: [f64; 3], _time_s: f64) -> [f64; 3] {
        [0.0, 0.0, 0.0]
    }

    /// Outward unit normal via central finite difference fallback when analytical is absent.
    fn surface_normal(&self, p: [f64; 3], time_s: f64) -> [f64; 3] {
        let eps = 1.0e-5;
        let gx = self.signed_distance([p[0] + eps, p[1], p[2]], time_s)
            - self.signed_distance([p[0] - eps, p[1], p[2]], time_s);
        let gy = self.signed_distance([p[0], p[1] + eps, p[2]], time_s)
            - self.signed_distance([p[0], p[1] - eps, p[2]], time_s);
        let gz = self.signed_distance([p[0], p[1], p[2] + eps], time_s)
            - self.signed_distance([p[0], p[1], p[2] - eps], time_s);
        let mag = (gx * gx + gy * gy + gz * gz).sqrt().max(1.0e-30);
        [gx / mag, gy / mag, gz / mag]
    }

    /// Thermal wall boundary model applied on the immersed surface.
    fn wall_boundary(&self, time_s: f64, p: [f64; 3]) -> FaceBoundary3D;
}

/// Stationary 3D sphere for planetary entry, hypersonic T4A, and VLEO rarefied benchmarks.
#[derive(Debug, Clone, Copy)]
pub struct SphereBody3D {
    /// Center coordinates in metres.
    pub center: [f64; 3],
    /// Radius in metres.
    pub radius_m: f64,
    /// Wall temperature in K (`None` selects adiabatic wall).
    pub wall_temperature_k: Option<f64>,
    /// Accommodation coefficient in `(0, 1]`.
    pub accommodation: f64,
}

impl BodySdf3D for SphereBody3D {
    fn signed_distance(&self, p: [f64; 3], _time_s: f64) -> f64 {
        let dx = p[0] - self.center[0];
        let dy = p[1] - self.center[1];
        let dz = p[2] - self.center[2];
        (dx * dx + dy * dy + dz * dz).sqrt() - self.radius_m
    }

    fn wall_boundary(&self, _time_s: f64, _p: [f64; 3]) -> FaceBoundary3D {
        match self.wall_temperature_k {
            Some(temperature_k) => FaceBoundary3D::IsothermalWall {
                temperature_k,
                velocity: [0.0; 3],
                accommodation: self.accommodation,
            },
            None => FaceBoundary3D::AdiabaticWall {
                velocity: [0.0; 3],
                accommodation: self.accommodation,
            },
        }
    }
}

/// Circular cylinder extruded along Z (ideal for 2D/3D cylinder cross-flow & rarefied Kn scans).
#[derive(Debug, Clone, Copy)]
pub struct CylinderZBody3D {
    /// Center `[x, y]` in metres.
    pub center_xy: [f64; 2],
    /// Radius in metres.
    pub radius_m: f64,
    /// Wall temperature in K.
    pub wall_temperature_k: f64,
    /// Accommodation coefficient in `(0, 1]`.
    pub accommodation: f64,
}

impl BodySdf3D for CylinderZBody3D {
    fn signed_distance(&self, p: [f64; 3], _time_s: f64) -> f64 {
        let dx = p[0] - self.center_xy[0];
        let dy = p[1] - self.center_xy[1];
        (dx * dx + dy * dy).sqrt() - self.radius_m
    }

    fn wall_boundary(&self, _time_s: f64, _p: [f64; 3]) -> FaceBoundary3D {
        FaceBoundary3D::IsothermalWall {
            temperature_k: self.wall_temperature_k,
            velocity: [0.0; 3],
            accommodation: self.accommodation,
        }
    }
}

/// 4-digit NACA airfoil extruded along Z (C172 NACA 2412 / NACA 0012).
#[derive(Debug, Clone, Copy)]
pub struct NacaAirfoilSlab3D {
    /// Leading-edge `[x, y]` anchor in metres.
    pub leading_edge_xy: [f64; 2],
    /// Chord length in metres.
    pub chord_m: f64,
    /// Thickness ratio (`0.12` for NACA xx12).
    pub thickness_ratio: f64,
    /// Maximum camber ratio (`0.02` for NACA 2412, `0.0` for NACA 0012).
    pub max_camber: f64,
    /// Position of max camber (`0.4` for NACA 2412).
    pub camber_pos: f64,
    /// Angle of attack in radians.
    pub aoa_rad: f64,
}

impl NacaAirfoilSlab3D {
    fn half_thickness(&self, xc: f64) -> f64 {
        5.0 * self.thickness_ratio
            * (0.296_9 * xc.sqrt() - 0.126_0 * xc - 0.351_6 * xc * xc + 0.284_3 * xc.powi(3)
                - 0.103_6 * xc.powi(4))
    }

    fn camber_y(&self, xc: f64) -> f64 {
        if self.max_camber <= 0.0 || self.camber_pos <= 0.0 || self.camber_pos >= 1.0 {
            return 0.0;
        }
        let p = self.camber_pos;
        if xc < p {
            (self.max_camber / (p * p)) * (2.0 * p * xc - xc * xc)
        } else {
            (self.max_camber / ((1.0 - p) * (1.0 - p))) * ((1.0 - 2.0 * p) + 2.0 * p * xc - xc * xc)
        }
    }
}

impl BodySdf3D for NacaAirfoilSlab3D {
    fn signed_distance(&self, p: [f64; 3], _time_s: f64) -> f64 {
        let rx = p[0] - self.leading_edge_xy[0];
        let ry = p[1] - self.leading_edge_xy[1];
        let c = self.aoa_rad.cos();
        let s = self.aoa_rad.sin();
        // Body coordinates rotated nose-down by aoa around leading edge
        let bx = (c * rx - s * ry) / self.chord_m;
        let by = (s * rx + c * ry) / self.chord_m;
        let xc = bx.clamp(0.0, 1.0);
        let yt = self.half_thickness(xc);
        let yc = self.camber_y(xc);
        if (0.0..=1.0).contains(&bx) {
            let dy = (by - yc).abs() - yt;
            let dx_edge = (bx.min(1.0 - bx)) * self.chord_m;
            if dy < 0.0 {
                (dy * self.chord_m).max(-dx_edge)
            } else {
                dy * self.chord_m
            }
        } else {
            let dx = if bx < 0.0 { -bx } else { bx - 1.0 };
            let dy = ((by - yc).abs() - yt).max(0.0);
            (dx * dx + dy * dy).sqrt() * self.chord_m
        }
    }

    fn wall_boundary(&self, _time_s: f64, _p: [f64; 3]) -> FaceBoundary3D {
        FaceBoundary3D::AdiabaticWall {
            velocity: [0.0; 3],
            accommodation: 1.0,
        }
    }
}

/// 3D flapping/heaving ellipsoid wing for insect/fruit-fly hover kinematics.
#[derive(Debug, Clone, Copy)]
pub struct FlappingEllipsoid3D {
    /// Neutral center `[x, y, z]` in metres.
    pub origin: [f64; 3],
    /// Semi-axes `[a, b, c]` (chord/2, thickness/2, span/2) in metres.
    pub semi_axes: [f64; 3],
    /// Flapping frequency in Hz.
    pub frequency_hz: f64,
    /// Heave / stroke amplitude in metres along X.
    pub stroke_amplitude_m: f64,
    /// Mean pitch amplitude in radians.
    pub pitch_amplitude_rad: f64,
}

impl FlappingEllipsoid3D {
    fn pose(&self, t: f64) -> ([f64; 3], [f64; 3], f64, f64) {
        let omega = 2.0 * PI * self.frequency_hz;
        let phi = omega * t;
        let cx = self.origin[0] + self.stroke_amplitude_m * phi.cos();
        let vx = -self.stroke_amplitude_m * omega * phi.sin();
        let theta = self.pitch_amplitude_rad * phi.sin();
        let theta_dot = self.pitch_amplitude_rad * omega * phi.cos();
        (
            [cx, self.origin[1], self.origin[2]],
            [vx, 0.0, 0.0],
            theta,
            theta_dot,
        )
    }
}

impl BodySdf3D for FlappingEllipsoid3D {
    fn signed_distance(&self, p: [f64; 3], time_s: f64) -> f64 {
        let (center, _, theta, _) = self.pose(time_s);
        let dx = p[0] - center[0];
        let dy = p[1] - center[1];
        let dz = p[2] - center[2];
        let ct = theta.cos();
        let st = theta.sin();
        let lx = ct * dx + st * dy;
        let ly = -st * dx + ct * dy;
        let [a, b, c] = self.semi_axes;
        let q0 = (lx / a).powi(2) + (ly / b).powi(2) + (dz / c).powi(2);
        let k = q0.sqrt().max(1.0e-12);
        let grad =
            2.0 * ((lx / (a * a)).powi(2) + (ly / (b * b)).powi(2) + (dz / (c * c)).powi(2)).sqrt();
        if q0 <= 1.0e-24 {
            -a.min(b).min(c)
        } else {
            (k - 1.0) * (2.0 * k / grad.max(1.0e-12))
        }
    }

    fn surface_velocity(&self, p: [f64; 3], time_s: f64) -> [f64; 3] {
        let (center, v_trans, _, theta_dot) = self.pose(time_s);
        let rx = p[0] - center[0];
        let ry = p[1] - center[1];
        [
            v_trans[0] - theta_dot * ry,
            v_trans[1] + theta_dot * rx,
            v_trans[2],
        ]
    }

    fn wall_boundary(&self, time_s: f64, p: [f64; 3]) -> FaceBoundary3D {
        FaceBoundary3D::AdiabaticWall {
            velocity: self.surface_velocity(p, time_s),
            accommodation: 1.0,
        }
    }
}
