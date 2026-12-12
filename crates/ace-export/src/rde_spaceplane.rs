//! Compiles RDE-RBCC spaceplane synthesis designs into verified `syspack` packages (`SystemKind::Spaceplane`).

use std::collections::BTreeMap;

use glam::DMat3;
use syspack::{
    ComponentRecord, DynamicsSpec, FeedRegimeRecord, FluidSpeciesRecord, JointRecord,
    MemoryPackageSource, RdeRbccRecord, SCHEMA_VERSION, SubsystemManifest, SyspackManifest,
    SystemKind, TankGeometryRecord, TankRecord, ThermalLinkRecord, ThermalNodeRecord,
    TpsShieldRecord, VerifiedSyspack,
};

use crate::AceExportError;

/// Conceptual RDE-RBCC spaceplane summary compiled into a `VerifiedSyspack` (`SystemKind::Spaceplane`).
#[derive(Debug, Clone, PartialEq)]
pub struct RdeSpaceplaneExportSpec {
    /// Package slug id (e.g. `"rde_spaceplane"`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Package semantic version string (e.g. `"0.1.0"`).
    pub version: String,
    /// Dry airframe/propulsion/avionics structural mass in kg.
    pub dry_mass_kg: f64,
    /// Loaded liquid hydrogen fuel mass in kg.
    pub lh2_mass_kg: f64,
    /// Loaded liquid oxygen oxidizer mass in kg.
    pub lox_mass_kg: f64,
    /// Payload mass in kg.
    pub payload_mass_kg: f64,
    /// Inlet cowl capture area in $\text{m}^2$.
    pub capture_area_m2: f64,
    /// Design on-shock cruise Mach number.
    pub design_mach: f64,
    /// Minimum supersonic inlet self-start Mach number.
    pub min_start_mach: f64,
    /// Isolator length-to-height ratio $L/H$.
    pub isolator_length_to_height: f64,
    /// Angle-of-attack distortion limit in radians.
    pub aoa_distortion_limit_rad: f64,
    /// Subcritical spillage drag coefficient.
    pub spillage_drag_coeff: f64,
    /// RDE combustor annular flow area in $\text{m}^2$.
    pub annulus_area_m2: f64,
    /// SERN exit-to-annulus area ratio.
    pub nozzle_area_ratio: f64,
    /// Kaemming–Paxson Equivalent Available Pressure gain coefficient.
    pub eap_gain_coeff: f64,
    /// Detonation heat-release combustion efficiency.
    pub combustion_efficiency: f64,
    /// CFD-calibrated Waltrup–Billig isolator unstart margin multiplier.
    pub isolator_unstart_factor: f64,
    /// Cooled combustor + SERN liner surface area in $\text{m}^2$.
    pub wall_area_m2: f64,
    /// Convective wall heat-transfer Stanton number.
    pub wall_stanton: f64,
    /// Embedded rocket-ejector thrust in N.
    pub ejector_rocket_thrust_n: f64,
    /// Vacuum specific impulse in closed-cycle rocket RDE mode in s.
    pub rocket_isp_vac_s: f64,
    /// Sea-level specific impulse in closed-cycle rocket RDE mode in s.
    pub rocket_isp_sl_s: f64,
    /// Operating oxidizer-to-fuel ratio in pure rocket RDE mode.
    pub rocket_o_f_ratio: f64,
    /// Forebody stagnation nose radius for TPS shield in m.
    pub nose_radius_m: f64,
    /// Ablative / hot-structure TPS wetted area in $\text{m}^2$.
    pub tps_area_m2: f64,
}

fn diag_inertia(ixx: f64, iyy: f64, izz: f64) -> [[f64; 3]; 3] {
    DMat3::from_diagonal(glam::DVec3::new(ixx, iyy, izz)).to_cols_array_2d()
}

fn component(
    key: &str,
    name: &str,
    parent: Option<&str>,
    translation_m: [f64; 3],
    dry_mass_kg: f64,
    inertia: [[f64; 3]; 3],
    thermal_capacity_j_k: f64,
) -> ComponentRecord {
    ComponentRecord {
        key: key.to_owned(),
        name: name.to_owned(),
        parent: parent.map(str::to_owned),
        translation_m,
        rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
        dry_mass_kg,
        dry_inertia_body: inertia,
        initial_fluid_mass_kg: 0.0,
        initial_payload_mass_kg: 0.0,
        attached: true,
        thermal_capacity_j_k,
        nominal_power_w: 0.0,
        joint: JointRecord::Fixed,
    }
}

/// Compiles `spec` into an in-memory `VerifiedSyspack`-validated package with
/// `SystemKind::Spaceplane`, cryogenic LH2/LOX tanks, RDE-RBCC propulsion,
/// regenerative cooling thermal network, and nose TPS shield.
pub fn compile_rde_spaceplane_to_syspack(
    spec: &RdeSpaceplaneExportSpec,
) -> Result<MemoryPackageSource, AceExportError> {
    let lh2_cap = (spec.lh2_mass_kg * 1.05).max(100.0);
    let lox_cap = (spec.lox_mass_kg * 1.05).max(100.0);
    let r_lh2 = (3.0 * (lh2_cap / 70.8) / (4.0 * core::f64::consts::PI))
        .cbrt()
        .max(0.4);
    let r_lox = (3.0 * (lox_cap / 1_141.0) / (4.0 * core::f64::consts::PI))
        .cbrt()
        .max(0.3);
    let body_mass = (spec.dry_mass_kg * 0.72).max(1_000.0);
    let nacelle_mass = (spec.dry_mass_kg * 0.18).max(400.0);
    let tps_mass = (spec.dry_mass_kg * 0.10).max(200.0);

    let mut payload_comp = component(
        "airframe",
        "Waverider Airframe",
        None,
        [0.0, 0.0, 0.0],
        body_mass,
        diag_inertia(4.5e4, 2.8e5, 3.1e5),
        4.2e6,
    );
    payload_comp.initial_payload_mass_kg = spec.payload_mass_kg.max(0.0);

    let mut lh2_bay = component(
        "lh2_tank_bay",
        "LH2 Cryogenic Tank Bay",
        Some("airframe"),
        [2.5, 0.0, 0.0],
        (body_mass * 0.12).max(100.0),
        diag_inertia(8.0e3, 2.5e4, 2.5e4),
        9.0e5,
    );
    lh2_bay.initial_fluid_mass_kg = spec.lh2_mass_kg.max(0.0);

    let mut lox_bay = component(
        "lox_tank_bay",
        "LOX Cryogenic Tank Bay",
        Some("airframe"),
        [-2.0, 0.0, 0.0],
        (body_mass * 0.08).max(100.0),
        diag_inertia(6.0e3, 1.5e4, 1.5e4),
        6.0e5,
    );
    lox_bay.initial_fluid_mass_kg = spec.lox_mass_kg.max(0.0);

    let nacelle = component(
        "rde_nacelle",
        "RDE-RBCC Propulsion Nacelle",
        Some("airframe"),
        [-5.5, 0.0, -0.4],
        nacelle_mass,
        diag_inertia(5.0e3, 1.2e4, 1.2e4),
        1.1e6,
    );
    let nose_tps = component(
        "nose_tps",
        "Leading-Edge & Nose TPS",
        Some("airframe"),
        [8.5, 0.0, 0.0],
        tps_mass,
        diag_inertia(2.5e3, 6.0e3, 6.0e3),
        1.4e6,
    );

    let subsystems = SubsystemManifest {
        tanks: vec![
            TankRecord {
                id: 1,
                site: "lh2_tank_bay".into(),
                center_local_m: [0.0, 0.0, 0.0],
                geometry: TankGeometryRecord::Sphere { radius_m: r_lh2 },
                species: FluidSpeciesRecord::LiquidHydrogen,
                fluid_density_kg_m3: Some(70.8),
                capacity_mass_kg: lh2_cap,
                initial_mass_kg: spec.lh2_mass_kg.max(1.0),
                minimum_unusable_kg: lh2_cap * 0.015,
                initial_pressure_pa: 280_000.0,
                initial_temperature_k: 21.0,
                feed_regime: FeedRegimeRecord::BladderOrDiaphragm,
                slosh: None,
                passive_heat_leak_w: 180.0,
            },
            TankRecord {
                id: 2,
                site: "lox_tank_bay".into(),
                center_local_m: [0.0, 0.0, 0.0],
                geometry: TankGeometryRecord::Sphere { radius_m: r_lox },
                species: FluidSpeciesRecord::LiquidOxygen,
                fluid_density_kg_m3: Some(1_141.0),
                capacity_mass_kg: lox_cap,
                initial_mass_kg: spec.lox_mass_kg.max(1.0),
                minimum_unusable_kg: lox_cap * 0.015,
                initial_pressure_pa: 320_000.0,
                initial_temperature_k: 90.0,
                feed_regime: FeedRegimeRecord::BladderOrDiaphragm,
                slosh: None,
                passive_heat_leak_w: 120.0,
            },
        ],
        rde_rbcc_engines: vec![RdeRbccRecord {
            site: "rde_nacelle".into(),
            mount_offset_local_m: [-0.8, 0.0, 0.0],
            thrust_axis_local: [1.0, 0.0, 0.0],
            capture_area_m2: spec.capture_area_m2,
            design_mach: spec.design_mach,
            min_start_mach: spec.min_start_mach,
            isolator_length_to_height: spec.isolator_length_to_height,
            aoa_distortion_limit_rad: spec.aoa_distortion_limit_rad,
            spillage_drag_coeff: spec.spillage_drag_coeff,
            unstart_moment_arm_m: [0.0, 0.35, 0.15],
            annulus_area_m2: spec.annulus_area_m2,
            nozzle_area_ratio: spec.nozzle_area_ratio,
            eap_gain_coeff: spec.eap_gain_coeff,
            combustion_efficiency: spec.combustion_efficiency,
            isolator_unstart_factor: spec.isolator_unstart_factor,
            wall_area_m2: spec.wall_area_m2,
            wall_stanton: spec.wall_stanton,
            max_regen_fuel_temp_k: 950.0,
            sern_lift_fraction: 0.08,
            sern_pitch_arm_m: 3.5,
            ejector_rocket_thrust_n: spec.ejector_rocket_thrust_n,
            rocket_isp_vac_s: spec.rocket_isp_vac_s,
            rocket_isp_sl_s: spec.rocket_isp_sl_s,
            rocket_o_f_ratio: spec.rocket_o_f_ratio,
            fuel_tank: 1,
            oxidizer_tank: Some(2),
            min_oxidizer_mass_fraction: 0.12,
            spool_tau_s: 0.08,
        }],
        thermal_nodes: vec![
            ThermalNodeRecord {
                site: "rde_nacelle".into(),
                heat_capacity_j_k: 1.1e6,
                initial_temp_k: 310.0,
                radiative_area_m2: spec.wall_area_m2,
                emissivity: 0.82,
                solar_absorptivity: 0.4,
                solar_area_m2: 2.0,
                convective_area_m2: spec.wall_area_m2,
                min_operating_temp_k: 180.0,
                max_operating_temp_k: 1_250.0,
            },
            ThermalNodeRecord {
                site: "nose_tps".into(),
                heat_capacity_j_k: 1.4e6,
                initial_temp_k: 295.0,
                radiative_area_m2: spec.tps_area_m2,
                emissivity: 0.88,
                solar_absorptivity: 0.65,
                solar_area_m2: spec.tps_area_m2 * 0.5,
                convective_area_m2: spec.tps_area_m2,
                min_operating_temp_k: 150.0,
                max_operating_temp_k: 2_200.0,
            },
            ThermalNodeRecord {
                site: "lh2_tank_bay".into(),
                heat_capacity_j_k: 9.0e5,
                initial_temp_k: 210.0,
                radiative_area_m2: 6.0,
                emissivity: 0.35,
                solar_absorptivity: 0.2,
                solar_area_m2: 2.0,
                convective_area_m2: 4.0,
                min_operating_temp_k: 20.0,
                max_operating_temp_k: 950.0,
            },
        ],
        thermal_links: vec![ThermalLinkRecord {
            node_a: "rde_nacelle".into(),
            node_b: "lh2_tank_bay".into(),
            conductance_w_k: 450.0,
            pumped_loop: true,
            pump_power_w: 1_200.0,
            requires_attachment: true,
            priority: 1,
        }],
        tps_shields: vec![TpsShieldRecord {
            site: "nose_tps".into(),
            nose_radius_m: spec.nose_radius_m,
            shield_area_m2: spec.tps_area_m2,
            char_surface_temp_k: 2_100.0,
            emissivity: 0.88,
            heat_of_ablation_j_kg: 1.4e7,
            backface_soak_fraction: 0.04,
            initial_ablator_mass_kg: 240.0,
            radiative_heating_coeff: 0.15,
        }],
        ..SubsystemManifest::default()
    };

    let manifest = SyspackManifest {
        schema_version: SCHEMA_VERSION,
        id: spec.id.clone(),
        name: spec.name.clone(),
        version: spec.version.clone(),
        kind: SystemKind::Spaceplane,
        assets: BTreeMap::new(),
        components: vec![payload_comp, lh2_bay, lox_bay, nacelle, nose_tps],
        dynamics: DynamicsSpec::MultibodyComposed {
            aero_elements: Vec::new(),
        },
        controls: syspack::ControlsSpec::default(),
        devices: Vec::new(),
        instrument_pack: None,
        parts: Vec::new(),
        typeface: None,
        subsystems,
    };

    let bytes = serde_json::to_vec_pretty(&manifest).map_err(AceExportError::ManifestEncode)?;
    let source = MemoryPackageSource::new(bytes, BTreeMap::new());
    VerifiedSyspack::load(&source).map_err(AceExportError::PackageRejected)?;
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaceplane_spec_compiles_to_verified_syspack() -> Result<(), Box<dyn std::error::Error>> {
        let spec = RdeSpaceplaneExportSpec {
            id: "rde_waverider_x1".into(),
            name: "RDE RBCC Spaceplane X-1".into(),
            version: "0.1.0".into(),
            dry_mass_kg: 18_500.0,
            lh2_mass_kg: 7_200.0,
            lox_mass_kg: 14_800.0,
            payload_mass_kg: 1_500.0,
            capture_area_m2: 2.8,
            design_mach: 5.5,
            min_start_mach: 1.7,
            isolator_length_to_height: 9.5,
            aoa_distortion_limit_rad: 0.22,
            spillage_drag_coeff: 0.42,
            annulus_area_m2: 0.55,
            nozzle_area_ratio: 6.5,
            eap_gain_coeff: 0.48,
            combustion_efficiency: 0.94,
            isolator_unstart_factor: 1.0,
            wall_area_m2: 9.2,
            wall_stanton: 2.8e-3,
            ejector_rocket_thrust_n: 360_000.0,
            rocket_isp_vac_s: 445.0,
            rocket_isp_sl_s: 380.0,
            rocket_o_f_ratio: 6.0,
            nose_radius_m: 0.18,
            tps_area_m2: 18.0,
        };
        let pkg = compile_rde_spaceplane_to_syspack(&spec)?;
        let verified = VerifiedSyspack::load(&pkg)?;
        assert_eq!(verified.manifest().kind, SystemKind::Spaceplane);
        assert_eq!(verified.manifest().subsystems.rde_rbcc_engines.len(), 1);
        assert_eq!(verified.manifest().subsystems.tanks.len(), 2);
        assert_eq!(verified.manifest().subsystems.tps_shields.len(), 1);
        Ok(())
    }
}
