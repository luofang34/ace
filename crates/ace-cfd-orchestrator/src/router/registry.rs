use std::process::Command;

use crate::{
    SolverBackendId, SolverDescriptor, SolverLicense, ValidityBand, router::FreeSoftwareCompliance,
};

fn binary_on_path(names: &[&str]) -> bool {
    names.iter().any(|name| {
        Command::new("sh")
            .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
            .status()
            .is_ok_and(|s| s.success())
    })
}

fn free_oci_runtimes() -> Vec<String> {
    vec!["podman".into(), "apptainer".into(), "lima".into()]
}

/// Probes host availability and returns descriptors for all 6 free-software CFD backends.
pub fn detect_available_solvers() -> Vec<SolverDescriptor> {
    vec![
        SolverDescriptor {
            id: SolverBackendId::AceCfdNative,
            license: SolverLicense::Agpl3Only,
            executable_names: vec!["aex".into()],
            container_image: "local/ace-rs:latest".into(),
            binary_available: true,
            in_process: true,
            validity: ValidityBand {
                re_min: 1.0e2,
                re_max: 2.0e6,
                mach_min: 1.2,
                mach_max: 25.0,
                kn_min: 0.0,
                kn_max: 1.0e-2,
                supports_fsi: false,
                supports_non_equilibrium: false,
                supports_native_sphere: true,
                supports_channel_1d: false,
                supports_general_geometry: false,
                supports_detonation: false,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: Vec::new(),
                free_build_requirements: vec![
                    "Verified by crates/ace-cfd/benchmarks/dependency_guard.py".into(),
                ],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::AceUgksNative,
            license: SolverLicense::Agpl3Only,
            executable_names: vec!["aex".into()],
            container_image: "local/ace-rs:latest".into(),
            binary_available: true,
            in_process: true,
            validity: ValidityBand {
                re_min: 0.0,
                re_max: 1.0e9,
                mach_min: 0.0,
                mach_max: 30.0,
                kn_min: 0.0,
                kn_max: f64::INFINITY,
                supports_fsi: false,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: true,
                supports_general_geometry: false,
                supports_detonation: true,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: Vec::new(),
                free_build_requirements: vec![
                    "Pure-Rust AGPL-3.0 1D/3D Octree UGKWP & reactive detonation kernel with mbd-core chemistry".into(),
                ],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::OpenFoam,
            license: SolverLicense::Gpl3OrLater,
            executable_names: vec![
                "simpleFoam".into(),
                "pimpleFoam".into(),
                "rhoCentralFoam".into(),
                "detonationFoam".into(),
            ],
            container_image: "opencfd/openfoam-default:2406".into(),
            binary_available: binary_on_path(&[
                "simpleFoam",
                "pimpleFoam",
                "rhoCentralFoam",
                "detonationFoam",
            ]),
            in_process: false,
            validity: ValidityBand {
                re_min: 1.0,
                re_max: 1.0e9,
                mach_min: 0.0,
                mach_max: 10.0,
                kn_min: 0.0,
                kn_max: 1.0e-2,
                supports_fsi: true,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: false,
                supports_general_geometry: true,
                supports_detonation: true,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: vec![
                    "ParMETIS (optional non-free partitioner)".into(),
                ],
                free_build_requirements: vec![
                    "Use Scotch (CeCILL-C) or KaHIP (MIT) mesh decomposition".into(),
                ],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::Su2,
            license: SolverLicense::Lgpl21OrLater,
            executable_names: vec!["SU2_CFD".into()],
            container_image: "su2code/su2:8.1.0".into(),
            binary_available: binary_on_path(&["SU2_CFD"]),
            in_process: false,
            validity: ValidityBand {
                re_min: 1.0e2,
                re_max: 1.0e9,
                mach_min: 0.02,
                mach_max: 25.0,
                kn_min: 0.0,
                kn_max: 1.0e-2,
                supports_fsi: true,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: false,
                supports_general_geometry: true,
                supports_detonation: false,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: vec![
                    "ParMETIS (University of Minnesota non-free)".into(),
                ],
                free_build_requirements: vec![
                    "Disable externals/parmetis; use METIS (Apache-2.0) or PT-Scotch (CeCILL-C)"
                        .into(),
                ],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::Eilmer4,
            license: SolverLicense::Gpl3,
            executable_names: vec!["e4shared".into(), "e4-nk-shared".into()],
            container_image: "uqgdtk/eilmer4:latest".into(),
            binary_available: binary_on_path(&["e4shared", "e4-nk-shared"]),
            in_process: false,
            validity: ValidityBand {
                re_min: 1.0e2,
                re_max: 1.0e9,
                mach_min: 0.0,
                mach_max: 40.0,
                kn_min: 0.0,
                kn_max: 1.0e-2,
                supports_fsi: false,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: false,
                supports_general_geometry: true,
                supports_detonation: true,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: Vec::new(),
                free_build_requirements: vec!["GPL-3.0 UQ GDTk toolchain".into()],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
        SolverDescriptor {
            id: SolverBackendId::SpartaDsmc,
            license: SolverLicense::Gpl2OrLater,
            executable_names: vec!["spa_mpi".into(), "sparta".into()],
            container_image: "sandialabs/sparta:latest".into(),
            binary_available: binary_on_path(&["spa_mpi", "sparta"]),
            in_process: false,
            validity: ValidityBand {
                re_min: 0.0,
                re_max: 1.0e5,
                mach_min: 0.0,
                mach_max: 50.0,
                kn_min: 1.0e-3,
                kn_max: f64::INFINITY,
                supports_fsi: false,
                supports_non_equilibrium: true,
                supports_native_sphere: false,
                supports_channel_1d: false,
                supports_general_geometry: true,
                supports_detonation: false,
            },
            compliance: FreeSoftwareCompliance {
                fsf_free: true,
                agpl3_compatible_via_gplv3: true,
                forbidden_nonfree_components: Vec::new(),
                free_build_requirements: vec!["GPL-2.0-or-later Sandia SPARTA build".into()],
                preferred_oci_runtimes: free_oci_runtimes(),
            },
        },
    ]
}
