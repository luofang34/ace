"""Oracle regime specification & quantitative scoring suite for 3D planetary UGKWP."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import tempfile
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any


@dataclass(frozen=True)
class OracleSpec:
    """Physical regime specification and FSF oracle routing metadata."""

    name: str
    mach: float
    reynolds: float
    knudsen: float
    planet: str
    primary_solver: str
    oracle_solver: str
    key_metric: str
    max_tolerance: float


ORACLE_SPECS: tuple[OracleSpec, ...] = (
    OracleSpec(
        name="fruit_fly_2d_hover",
        mach=0.01,
        reynolds=120.0,
        knudsen=1.0e-4,
        planet="earth",
        primary_solver="ace_ugks_native",
        oracle_solver="openfoam_fsf",
        key_metric="mean_lift_drag_ratio",
        max_tolerance=0.05,
    ),
    OracleSpec(
        name="c172_naca2412_re3e6",
        mach=0.18,
        reynolds=3.0e6,
        knudsen=1.0e-7,
        planet="earth",
        primary_solver="ace_ugks_native",
        oracle_solver="su2_fsf",
        key_metric="cl_cd_polar",
        max_tolerance=0.04,
    ),
    OracleSpec(
        name="rae2822_transonic",
        mach=0.729,
        reynolds=6.5e6,
        knudsen=1.0e-7,
        planet="earth",
        primary_solver="ace_ugks_native",
        oracle_solver="su2_fsf",
        key_metric="shock_position_cp",
        max_tolerance=0.05,
    ),
    OracleSpec(
        name="t4a_mars_entry",
        mach=6.0,
        reynolds=1.6e4,
        knudsen=2.0e-3,
        planet="mars",
        primary_solver="ace_ugks_native",
        oracle_solver="eilmer4_fsf",
        key_metric="stagnation_pitot_and_heat_flux",
        max_tolerance=0.10,
    ),
    OracleSpec(
        name="vleo_kn1",
        mach=22.0,
        reynolds=40.0,
        knudsen=1.0,
        planet="earth_vleo",
        primary_solver="ace_ugks_native",
        oracle_solver="sparta_fsf",
        key_metric="rarefied_drag_slip_and_mass_drift",
        max_tolerance=0.05,
    ),
)

DEFAULT_SPECS: tuple[str, ...] = tuple(spec.name for spec in ORACLE_SPECS)


def list_oracle_specs() -> list[dict[str, Any]]:
    """Returns all 5 golden multi-regime Oracle specifications as dicts."""
    return [asdict(spec) for spec in ORACLE_SPECS]


def build_problem_spec_dict(spec_name: str) -> dict[str, Any]:
    """Builds a valid `FluidProblemSpec` JSON dict for a golden regime."""
    specs: dict[str, dict[str, Any]] = {
        "fruit_fly_2d_hover": {
            "name": "fruit_fly_2d_hover",
            "geometry": {
                "kind": "octree_body_3d",
                "reference_length_m": 0.003,
                "max_level": 1,
                "two_temperature": False,
            },
            "freestream": {
                "speed_m_s": 3.4,
                "density_kg_m3": 1.225,
                "pressure_pa": 101_325.0,
                "temperature_k": 288.15,
                "viscosity_pa_s": 1.789e-5,
                "conductivity_w_m_k": 0.0253,
                "gas_constant_j_kg_k": 287.05,
                "gamma": 1.4,
                "gas": "earth_air",
            },
            "wall": {"kind": "adiabatic"},
            "physics": {"fsi_coupled": False, "unsteady": True},
            "fidelity": "standard",
        },
        "c172_naca2412_re3e6": {
            "name": "c172_naca2412_re3e6",
            "geometry": {
                "kind": "octree_body_3d",
                "reference_length_m": 1.4,
                "max_level": 1,
                "two_temperature": False,
            },
            "freestream": {
                "speed_m_s": 61.7,
                "density_kg_m3": 1.225,
                "pressure_pa": 101_325.0,
                "temperature_k": 288.15,
                "viscosity_pa_s": 1.789e-5,
                "conductivity_w_m_k": 0.0253,
                "gas_constant_j_kg_k": 287.05,
                "gamma": 1.4,
                "gas": "earth_air",
            },
            "wall": {"kind": "adiabatic"},
            "physics": {},
            "fidelity": "standard",
        },
        "rae2822_transonic": {
            "name": "rae2822_transonic",
            "geometry": {
                "kind": "octree_body_3d",
                "reference_length_m": 0.6,
                "max_level": 1,
                "two_temperature": False,
            },
            "freestream": {
                "speed_m_s": 248.0,
                "density_kg_m3": 0.66,
                "pressure_pa": 54_000.0,
                "temperature_k": 250.0,
                "viscosity_pa_s": 1.59e-5,
                "conductivity_w_m_k": 0.0225,
                "gas_constant_j_kg_k": 287.05,
                "gamma": 1.4,
                "gas": "earth_air",
            },
            "wall": {"kind": "adiabatic"},
            "physics": {},
            "fidelity": "standard",
        },
        "t4a_mars_entry": {
            "name": "t4a_mars_entry",
            "geometry": {
                "kind": "octree_body_3d",
                "reference_length_m": 0.2,
                "max_level": 1,
                "two_temperature": True,
            },
            "freestream": {
                "speed_m_s": 1_360.0,
                "density_kg_m3": 0.002,
                "pressure_pa": 76.0,
                "temperature_k": 200.0,
                "viscosity_pa_s": 1.01e-5,
                "conductivity_w_m_k": 0.011,
                "gas_constant_j_kg_k": 191.8,
                "gamma": 1.3,
                "gas": "mars_co2",
            },
            "wall": {"kind": "isothermal", "temperature_k": 300.0},
            "physics": {"non_equilibrium_chemistry": True},
            "fidelity": "standard",
        },
        "vleo_kn1": {
            "name": "vleo_kn1",
            "geometry": {
                "kind": "octree_body_3d",
                "reference_length_m": 0.5,
                "max_level": 1,
                "two_temperature": False,
            },
            "freestream": {
                "speed_m_s": 7_800.0,
                "density_kg_m3": 3.0e-10,
                "pressure_pa": 1.5e-4,
                "temperature_k": 900.0,
                "viscosity_pa_s": 4.2e-5,
                "conductivity_w_m_k": 0.06,
                "gas_constant_j_kg_k": 500.0,
                "gamma": 1.66,
                "gas": "earth_vleo",
            },
            "wall": {"kind": "isothermal", "temperature_k": 300.0},
            "physics": {"rarefied_dsmc": True},
            "fidelity": "standard",
        },
    }
    if spec_name not in specs:
        raise ValueError(f"unknown oracle spec: {spec_name}")
    return specs[spec_name]


def score_calibration_report(report: dict[str, Any]) -> dict[str, Any]:
    """Evaluates native `ugkwp3d_calibrate` JSON output against quantitative gates."""
    fourier = report["fourier_earth_air_prandtl"]
    couette = report["couette_and_turbulent_channel"]
    wedge = report["mach6_sphere_wedge_pitot"]
    rarefied = report["rarefied_kn05_couette"]

    checks = {
        "fourier_prandtl_err_pct": {
            "value": float(fourier["rel_err_pct"]),
            "limit": 4.0,
            "passed": float(fourier["rel_err_pct"]) <= 4.0,
        },
        "couette_shear_err_pct": {
            "value": float(couette["rel_err_pct"]),
            "limit": 4.0,
            "passed": float(couette["rel_err_pct"]) <= 4.0,
        },
        "mach6_gcl_err": {
            "value": float(wedge["gcl_err"]),
            "limit": 1.0e-11,
            "passed": float(wedge["gcl_err"]) <= 1.0e-11,
        },
        "mach6_pitot_err_pct": {
            "value": float(wedge["pitot_err_pct"]),
            "limit": 10.0,
            "passed": float(wedge["pitot_err_pct"]) <= 10.0,
        },
        "rarefied_mass_drift": {
            "value": float(rarefied["mass_drift"]),
            "limit": 1.0e-10,
            "passed": float(rarefied["mass_drift"]) <= 1.0e-10,
        },
        "rarefied_slip_ratio": {
            "value": float(rarefied["slip_ratio"]),
            "limit": [0.05, 0.50],
            "passed": 0.05 <= float(rarefied["slip_ratio"]) <= 0.50,
        },
    }
    passed_all = all(item["passed"] for item in checks.values())
    return {
        "passed": passed_all,
        "checks": checks,
        "oracle_spec_count": len(ORACLE_SPECS),
        "oracle_specs": [spec.name for spec in ORACLE_SPECS],
    }


def _aex_command(repo_root: Path) -> list[str]:
    rel = repo_root / "target" / "release" / "aex"
    if rel.is_file():
        return [str(rel)]
    return ["cargo", "run", "--quiet", "--release", "--bin", "aex", "--"]


def run_route_smoke(spec_name: str, repo_root: Path) -> dict[str, Any]:
    """Runs `aex cfd-route` in an isolated temporary directory without touching `runs/`."""
    spec_dict = build_problem_spec_dict(spec_name)
    with tempfile.TemporaryDirectory() as tmp_dir:
        tmp_path = Path(tmp_dir)
        problem_path = tmp_path / f"{spec_name}.json"
        bundle_path = tmp_path / "bundle"
        problem_path.write_text(json.dumps(spec_dict, indent=2), encoding="utf-8")
        cmd = [
            *_aex_command(repo_root),
            "cfd-route",
            str(problem_path),
            "--bundle-dir",
            str(bundle_path),
            "--run-native",
            "--format",
            "json",
        ]
        proc = subprocess.run(cmd, cwd=repo_root, capture_output=True, text=True, check=True)
        payload = json.loads(proc.stdout)
        summary = payload["summary"]
        vtu_files = sorted(p.name for p in bundle_path.glob("*.vtu"))
        return {
            "spec_name": spec_name,
            "primary_solver": payload["routing"]["primary"],
            "executed_live": bool(summary["executed_live"]),
            "max_wall_pressure_pa": summary.get("max_wall_pressure_pa"),
            "cd": summary.get("cd"),
            "vtu_artifacts": vtu_files,
        }


def compare_physical_reports(lhs: dict[str, Any], rhs: dict[str, Any], tol: float = 1.0e-12) -> list[str]:
    """Compares two `ugkwp3d_calibrate` JSON reports excluding timing fields."""
    diffs: list[str] = []
    skip_keys = {"wall_ms", "cell_steps_per_sec"}
    for case, l_vals in lhs.items():
        r_vals = rhs.get(case, {})
        for key, lv in l_vals.items():
            if key in skip_keys:
                continue
            rv = r_vals.get(key)
            if isinstance(lv, (int, float)) and isinstance(rv, (int, float)):
                scale = max(abs(float(lv)), abs(float(rv)), 1.0)
                if abs(float(lv) - float(rv)) / scale > tol:
                    diffs.append(f"{case}.{key}: {lv} vs {rv}")
            elif lv != rv:
                diffs.append(f"{case}.{key}: {lv} vs {rv}")
    return diffs


def verify_thread_determinism(repo_root: Path) -> dict[str, Any]:
    """Runs `ugkwp3d_calibrate` under 1 and 4 Rayon threads and asserts exact equivalence."""
    exe = repo_root / "target" / "release" / "examples" / "ugkwp3d_calibrate"
    if not exe.is_file():
        subprocess.run(
            ["cargo", "build", "--release", "-p", "ace-cfd", "--example", "ugkwp3d_calibrate"],
            cwd=repo_root,
            check=True,
        )
    reports = {}
    for threads in ("1", "4"):
        env = os.environ.copy()
        env["RAYON_NUM_THREADS"] = threads
        out = subprocess.run([str(exe)], cwd=repo_root, env=env, capture_output=True, text=True, check=True)
        reports[threads] = json.loads(out.stdout)
    diffs = compare_physical_reports(reports["1"], reports["4"])
    return {"passed": len(diffs) == 0, "diffs": diffs, "threads_tested": ["1", "4"]}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--report-json", type=Path, help="Path to ugkwp3d_calibrate JSON.")
    parser.add_argument("--route-smoke", action="append", help="Oracle spec name to route live.")
    parser.add_argument("--route-all", action="store_true", help="Route all 5 golden specs live.")
    parser.add_argument("--verify-threads", action="store_true", help="Check 1 vs 4 thread determinism.")
    parser.add_argument("--repo-root", type=Path, default=Path("."))
    args = parser.parse_args(argv)

    output: dict[str, Any] = {"specs": list_oracle_specs()}
    failed = False
    if args.report_json is not None:
        raw = json.loads(args.report_json.read_text(encoding="utf-8"))
        scorecard = score_calibration_report(raw)
        output["scorecard"] = scorecard
        failed = failed or (not scorecard["passed"])
    if args.verify_threads:
        det = verify_thread_determinism(args.repo_root)
        output["thread_determinism"] = det
        failed = failed or (not det["passed"])
    smoke_names = list(DEFAULT_SPECS) if args.route_all else (args.route_smoke or [])
    if smoke_names:
        results = [run_route_smoke(name, args.repo_root) for name in smoke_names]
        output["route_smoke"] = results
        if any((not r["executed_live"]) or (not r["vtu_artifacts"]) for r in results):
            failed = True
    print(json.dumps(output, indent=2, sort_keys=True))
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
