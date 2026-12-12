use super::super::flux_3d::local_basis;
use super::super::mesh::FaceBoundary3D;
use super::thermo::{MAX_REACTIVE_SPECIES, ReactiveConserved, ReactiveMixture, ReactivePrimitive};

#[derive(Debug, Clone, Copy)]
pub(crate) struct ReactiveFaceOutput {
    pub flux: ReactiveConserved,
    pub wall_heat_flux_w_m2: f64,
    pub is_wall: bool,
    pub is_outlet: bool,
    pub is_injector: bool,
    pub injector_blocked: bool,
    pub mass_flow_kg_s: f64,
    pub exit_total_pressure_pa: f64,
}

impl ReactiveFaceOutput {
    const ZERO: Self = Self {
        flux: ReactiveConserved::ZERO,
        wall_heat_flux_w_m2: 0.0,
        is_wall: false,
        is_outlet: false,
        is_injector: false,
        injector_blocked: false,
        mass_flow_kg_s: 0.0,
        exit_total_pressure_pa: 0.0,
    };
}

/// Multi-species HLLC Riemann solver in face frame `(n, t1, t2)` returning global conservative flux.
pub(crate) fn hllc_multi_species_flux(
    mix: &ReactiveMixture,
    p_l: &ReactivePrimitive,
    p_r: &ReactivePrimitive,
    normal: [f64; 3],
) -> ReactiveConserved {
    let (n, t1, t2) = local_basis(normal);
    let ul = to_local_vel(p_l.velocity, n, t1, t2);
    let ur = to_local_vel(p_r.velocity, n, t1, t2);
    let al = mix.sound_speed(p_l);
    let ar = mix.sound_speed(p_r);
    let s_l = (ul[0] - al).min(ur[0] - ar);
    let s_r = (ul[0] + al).max(ur[0] + ar);

    let f_loc = if s_l >= 0.0 {
        euler_local(mix, p_l, ul)
    } else if s_r <= 0.0 {
        euler_local(mix, p_r, ur)
    } else {
        let denom = p_l.density * (s_l - ul[0]) - p_r.density * (s_r - ur[0]);
        let denom = if denom.abs() < 1.0e-12 {
            -1.0e-12
        } else {
            denom
        };
        let s_star = (p_r.pressure - p_l.pressure + p_l.density * ul[0] * (s_l - ul[0])
            - p_r.density * ur[0] * (s_r - ur[0]))
            / denom;
        if s_star >= 0.0 {
            hllc_star_flux(mix, p_l, ul, s_l, s_star)
        } else {
            hllc_star_flux(mix, p_r, ur, s_r, s_star)
        }
    };
    to_global_flux(mix.num_species, &f_loc, n, t1, t2)
}

fn hllc_star_flux(
    mix: &ReactiveMixture,
    p: &ReactivePrimitive,
    u_loc: [f64; 3],
    s_k: f64,
    s_star: f64,
) -> ReactiveConserved {
    let rho = p.density;
    let e_int = mix.internal_energy(p.temperature_k, &p.mass_fractions);
    let e_tot = e_int + 0.5 * (u_loc[0] * u_loc[0] + u_loc[1] * u_loc[1] + u_loc[2] * u_loc[2]);
    let d_sk_star = s_k - s_star;
    let factor = if d_sk_star.abs() < 1.0e-12 {
        rho
    } else {
        (rho * (s_k - u_loc[0]) / d_sk_star).clamp(1.0e-6 * rho, 100.0 * rho)
    };
    let d_sk_u = s_k - u_loc[0];
    let e_star = if d_sk_u.abs() < 1.0e-12 {
        e_tot
    } else {
        e_tot + (s_star - u_loc[0]) * (s_star + p.pressure / (rho * d_sk_u))
    };

    let f_k = euler_local(mix, p, u_loc);
    let u_star_mom = [factor * s_star, factor * u_loc[1], factor * u_loc[2]];
    let u_k_mom = [rho * u_loc[0], rho * u_loc[1], rho * u_loc[2]];
    let mut out = ReactiveConserved::ZERO;
    out.mass = f_k.mass + s_k * (factor - rho);
    for d in 0..3 {
        out.momentum[d] = f_k.momentum[d] + s_k * (u_star_mom[d] - u_k_mom[d]);
    }
    out.total_energy = f_k.total_energy + s_k * (factor * e_star - rho * e_tot);
    for i in 0..mix.num_species {
        let yi = p.mass_fractions[i].max(0.0);
        out.species_rho[i] = f_k.species_rho[i] + s_k * (factor * yi - rho * yi);
    }
    out
}

fn euler_local(mix: &ReactiveMixture, p: &ReactivePrimitive, u_loc: [f64; 3]) -> ReactiveConserved {
    let rho = p.density;
    let h_tot = mix.enthalpy(p.temperature_k, &p.mass_fractions)
        + 0.5 * (u_loc[0] * u_loc[0] + u_loc[1] * u_loc[1] + u_loc[2] * u_loc[2]);
    let mdot = rho * u_loc[0];
    let mut out = ReactiveConserved {
        mass: mdot,
        momentum: [
            mdot * u_loc[0] + p.pressure,
            mdot * u_loc[1],
            mdot * u_loc[2],
        ],
        total_energy: mdot * h_tot,
        species_rho: [0.0; MAX_REACTIVE_SPECIES],
    };
    for i in 0..mix.num_species {
        out.species_rho[i] = mdot * p.mass_fractions[i].max(0.0);
    }
    out
}

/// Evaluates viscous stress, Fourier heat conduction, and Le=1 Fickian enthalpy-species diffusion.
#[allow(clippy::too_many_arguments)]
pub(crate) fn interior_diffusive_flux(
    mix: &ReactiveMixture,
    p_l: &ReactivePrimitive,
    p_r: &ReactivePrimitive,
    _normal: [f64; 3],
    dist_lr: f64,
    mu_turb: f64,
) -> ReactiveConserved {
    let d_inv = 1.0 / dist_lr.max(1.0e-9);
    let t_avg = 0.5 * (p_l.temperature_k + p_r.temperature_k);
    let y_avg: [f64; MAX_REACTIVE_SPECIES] =
        std::array::from_fn(|i| 0.5 * (p_l.mass_fractions[i] + p_r.mass_fractions[i]));
    let rho_avg = 0.5 * (p_l.density + p_r.density);
    let mu_eff = mix.viscosity(t_avg, &y_avg) + mu_turb;
    let cp_avg = mix.cp(t_avg, &y_avg);
    let kappa_eff = mix.thermal_conductivity(t_avg, &y_avg) + cp_avg * mu_turb / 0.9;
    let diff_d = mu_eff / rho_avg.max(1.0e-6); // Sc ~ 1.0

    let du = [
        (p_r.velocity[0] - p_l.velocity[0]) * d_inv,
        (p_r.velocity[1] - p_l.velocity[1]) * d_inv,
        (p_r.velocity[2] - p_l.velocity[2]) * d_inv,
    ];
    let u_avg = [
        0.5 * (p_l.velocity[0] + p_r.velocity[0]),
        0.5 * (p_l.velocity[1] + p_r.velocity[1]),
        0.5 * (p_l.velocity[2] + p_r.velocity[2]),
    ];
    let tau_n = [mu_eff * du[0], mu_eff * du[1], mu_eff * du[2]];
    let work = tau_n[0] * u_avg[0] + tau_n[1] * u_avg[1] + tau_n[2] * u_avg[2];
    let q_fourier = -kappa_eff * (p_r.temperature_k - p_l.temperature_k) * d_inv;

    let mut diff_enthalpy = 0.0;
    let mut sp_flux = [0.0_f64; MAX_REACTIVE_SPECIES];
    for i in 0..mix.num_species {
        if let Some(sp) = mix.species[i] {
            let j_i = -rho_avg * diff_d * (p_r.mass_fractions[i] - p_l.mass_fractions[i]) * d_inv;
            sp_flux[i] = j_i;
            diff_enthalpy += sp.specific_enthalpy_j_kg(t_avg) * j_i;
        }
    }

    ReactiveConserved {
        mass: 0.0,
        momentum: [-tau_n[0], -tau_n[1], -tau_n[2]],
        total_energy: q_fourier + diff_enthalpy - work,
        species_rho: sp_flux,
    }
}

/// Evaluates reactive boundary condition fluxes including dynamic `ChokedMicroInjector` cutoff.
#[allow(clippy::too_many_arguments)]
pub(crate) fn boundary_reactive_flux(
    mix: &ReactiveMixture,
    p_c: &ReactivePrimitive,
    bc: FaceBoundary3D,
    normal: [f64; 3],
    area: f64,
    normal_dist: f64,
    injector_y: &[f64; MAX_REACTIVE_SPECIES],
    partner_prim: Option<&ReactivePrimitive>,
    mu_turb: f64,
) -> ReactiveFaceOutput {
    let mut out = ReactiveFaceOutput::ZERO;
    match bc {
        FaceBoundary3D::Periodic { .. } => {
            if let Some(pr) = partner_prim {
                out.flux = hllc_multi_species_flux(mix, p_c, pr, normal);
            }
        }
        FaceBoundary3D::Symmetry => {
            out.flux = inviscid_wall_reflection(p_c, normal, mix.num_species);
        }
        FaceBoundary3D::Outflow => {
            let p_out = ReactivePrimitive {
                pressure: p_c.pressure,
                ..*p_c
            };
            out.flux = hllc_multi_species_flux(mix, p_c, &p_out, normal);
            out.is_outlet = true;
            let vn = p_c.velocity[0] * normal[0]
                + p_c.velocity[1] * normal[1]
                + p_c.velocity[2] * normal[2];
            out.mass_flow_kg_s = p_c.density * vn * area;
            out.exit_total_pressure_pa = stagnation_pressure(mix, p_c);
        }
        FaceBoundary3D::SubsonicPressureOutlet { back_pressure_pa } => {
            let p_ghost = ReactivePrimitive {
                pressure: back_pressure_pa.max(1.0),
                ..*p_c
            };
            out.flux = hllc_multi_species_flux(mix, p_c, &p_ghost, normal);
            out.is_outlet = true;
            let vn = p_c.velocity[0] * normal[0]
                + p_c.velocity[1] * normal[1]
                + p_c.velocity[2] * normal[2];
            out.mass_flow_kg_s = p_c.density * vn * area;
            out.exit_total_pressure_pa = stagnation_pressure(mix, p_c);
        }
        FaceBoundary3D::SupersonicInlet {
            density,
            velocity,
            pressure,
        } => {
            let r_mix = mix.specific_gas_constant(injector_y);
            let t = (pressure / (density * r_mix)).max(50.0);
            let p_in = ReactivePrimitive {
                density: density.max(1.0e-12),
                velocity,
                pressure: pressure.max(1.0),
                temperature_k: t,
                mass_fractions: *injector_y,
            };
            out.flux = hllc_multi_species_flux(mix, p_c, &p_in, normal);
        }
        FaceBoundary3D::ChokedMicroInjector {
            plenum_pressure_pa,
            plenum_temperature_k,
            area_ratio,
            ..
        } => {
            out.is_injector = true;
            if p_c.pressure >= plenum_pressure_pa {
                out.injector_blocked = true;
                out.flux = inviscid_wall_reflection(p_c, normal, mix.num_species);
            } else {
                let g = mix.gamma(plenum_temperature_k, injector_y);
                let r_mix = mix.specific_gas_constant(injector_y);
                let p_crit = plenum_pressure_pa * (2.0 / (g + 1.0)).powf(g / (g - 1.0));
                let p_inj = p_crit.max(p_c.pressure);
                let pr = (p_inj / plenum_pressure_pa).clamp(0.05, 0.9999);
                let t_inj = plenum_temperature_k * pr.powf((g - 1.0) / g);
                let mach2 = ((2.0 / (g - 1.0)) * (pr.powf(-(g - 1.0) / g) - 1.0)).clamp(0.01, 1.0);
                let u_inj = mach2.sqrt() * (g * r_mix * t_inj).sqrt();
                let rho_inj = p_inj / (r_mix * t_inj);
                // Normal points outward (from fluid into injector plenum); inflow is along -normal
                let p_jet = ReactivePrimitive {
                    density: rho_inj,
                    velocity: [-u_inj * normal[0], -u_inj * normal[1], -u_inj * normal[2]],
                    pressure: p_inj,
                    temperature_k: t_inj,
                    mass_fractions: *injector_y,
                };
                let f_jet = hllc_multi_species_flux(mix, p_c, &p_jet, normal);
                let f_wall = inviscid_wall_reflection(p_c, normal, mix.num_species);
                let ar = area_ratio.clamp(0.05, 1.0);
                out.flux.add_scaled(&f_jet, ar);
                out.flux.add_scaled(&f_wall, 1.0 - ar);
                out.mass_flow_kg_s = rho_inj * u_inj * ar * area;
            }
        }
        FaceBoundary3D::IsothermalWall {
            temperature_k,
            velocity,
            ..
        } => {
            out.is_wall = true;
            let mu = mix.viscosity(temperature_k, &p_c.mass_fractions) + mu_turb;
            let cp = mix.cp(p_c.temperature_k, &p_c.mass_fractions);
            let kappa =
                mix.thermal_conductivity(temperature_k, &p_c.mass_fractions) + cp * mu_turb / 0.9;
            let mut f_tot = inviscid_wall_reflection(p_c, normal, mix.num_species);
            let dn = normal_dist.max(1.0e-7);
            let shear = [
                mu * (p_c.velocity[0] - velocity[0]) / dn,
                mu * (p_c.velocity[1] - velocity[1]) / dn,
                mu * (p_c.velocity[2] - velocity[2]) / dn,
            ];
            for d in 0..3 {
                f_tot.momentum[d] += shear[d];
            }
            let qw = kappa * (p_c.temperature_k - temperature_k) / dn;
            f_tot.total_energy += qw;
            out.wall_heat_flux_w_m2 = qw;
            out.flux = f_tot;
        }
        FaceBoundary3D::AdiabaticWall { velocity, .. } => {
            out.is_wall = true;
            let mu = mix.viscosity(p_c.temperature_k, &p_c.mass_fractions) + mu_turb;
            let mut f_tot = inviscid_wall_reflection(p_c, normal, mix.num_species);
            let dn = normal_dist.max(1.0e-7);
            for d in 0..3 {
                f_tot.momentum[d] += mu * (p_c.velocity[d] - velocity[d]) / dn;
            }
            out.flux = f_tot;
        }
        FaceBoundary3D::RadiativeWall { .. } => {
            out.is_wall = true;
            let mu = mix.viscosity(p_c.temperature_k, &p_c.mass_fractions) + mu_turb;
            let mut f_tot = inviscid_wall_reflection(p_c, normal, mix.num_species);
            let dn = normal_dist.max(1.0e-7);
            for d in 0..3 {
                f_tot.momentum[d] += mu * p_c.velocity[d] / dn;
            }
            out.flux = f_tot;
        }
        _ => {
            out.flux = hllc_multi_species_flux(mix, p_c, p_c, normal);
        }
    }
    out
}

fn inviscid_wall_reflection(
    p: &ReactivePrimitive,
    normal: [f64; 3],
    num_sp: usize,
) -> ReactiveConserved {
    let mut f = ReactiveConserved::ZERO;
    f.momentum = [
        p.pressure * normal[0],
        p.pressure * normal[1],
        p.pressure * normal[2],
    ];
    let _ = num_sp;
    f
}

pub(crate) fn stagnation_pressure(mix: &ReactiveMixture, p: &ReactivePrimitive) -> f64 {
    let g = mix.gamma(p.temperature_k, &p.mass_fractions);
    let a = mix.sound_speed(p);
    let v2 = p.velocity[0] * p.velocity[0]
        + p.velocity[1] * p.velocity[1]
        + p.velocity[2] * p.velocity[2];
    let m2 = v2 / (a * a).max(1.0);
    p.pressure * (1.0 + 0.5 * (g - 1.0) * m2).powf(g / (g - 1.0))
}

fn to_local_vel(v: [f64; 3], n: [f64; 3], t1: [f64; 3], t2: [f64; 3]) -> [f64; 3] {
    [
        v[0] * n[0] + v[1] * n[1] + v[2] * n[2],
        v[0] * t1[0] + v[1] * t1[1] + v[2] * t1[2],
        v[0] * t2[0] + v[1] * t2[1] + v[2] * t2[2],
    ]
}

fn to_global_flux(
    num_sp: usize,
    f: &ReactiveConserved,
    n: [f64; 3],
    t1: [f64; 3],
    t2: [f64; 3],
) -> ReactiveConserved {
    let mut out = ReactiveConserved {
        mass: f.mass,
        momentum: [
            f.momentum[0] * n[0] + f.momentum[1] * t1[0] + f.momentum[2] * t2[0],
            f.momentum[0] * n[1] + f.momentum[1] * t1[1] + f.momentum[2] * t2[1],
            f.momentum[0] * n[2] + f.momentum[1] * t1[2] + f.momentum[2] * t2[2],
        ],
        total_energy: f.total_energy,
        species_rho: [0.0; MAX_REACTIVE_SPECIES],
    };
    out.species_rho[..num_sp].copy_from_slice(&f.species_rho[..num_sp]);
    out
}
