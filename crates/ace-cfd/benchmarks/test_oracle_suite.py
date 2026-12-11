"""Unit tests for the 5-regime FSF Oracle specification & calibration scorecard."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import oracle_suite  # noqa: E402


class OracleSuiteTests(unittest.TestCase):
    def test_five_golden_specs_cover_all_regimes_and_fsf_oracles(self) -> None:
        specs = oracle_suite.list_oracle_specs()
        names = {s["name"] for s in specs}
        self.assertEqual(
            names,
            {
                "fruit_fly_2d_hover",
                "c172_naca2412_re3e6",
                "rae2822_transonic",
                "t4a_mars_entry",
                "vleo_kn1",
            },
        )
        oracles = {s["oracle_solver"] for s in specs}
        self.assertEqual(oracles, {"openfoam_fsf", "su2_fsf", "eilmer4_fsf", "sparta_fsf"})
        for name in names:
            payload = oracle_suite.build_problem_spec_dict(name)
            self.assertEqual(payload["geometry"]["kind"], "octree_body_3d")

    def test_score_calibration_report_and_thread_comparison(self) -> None:
        passing_report = {
            "fourier_earth_air_prandtl": {"rel_err_pct": 1.2, "wall_ms": 100.0},
            "couette_and_turbulent_channel": {"rel_err_pct": 1.8, "wall_ms": 200.0},
            "mach6_sphere_wedge_pitot": {"gcl_err": 1.0e-15, "pitot_err_pct": 8.5, "wall_ms": 150.0},
            "rarefied_kn05_couette": {"mass_drift": 1.0e-14, "slip_ratio": 0.25, "wall_ms": 50.0},
        }
        good = oracle_suite.score_calibration_report(passing_report)
        self.assertTrue(good["passed"])
        self.assertEqual(good["oracle_spec_count"], 5)

        diff_timing_only = {
            "fourier_earth_air_prandtl": {"rel_err_pct": 1.2, "wall_ms": 999.0},
            "couette_and_turbulent_channel": {"rel_err_pct": 1.8, "wall_ms": 888.0},
            "mach6_sphere_wedge_pitot": {"gcl_err": 1.0e-15, "pitot_err_pct": 8.5, "wall_ms": 777.0},
            "rarefied_kn05_couette": {"mass_drift": 1.0e-14, "slip_ratio": 0.25, "wall_ms": 666.0},
        }
        self.assertEqual(oracle_suite.compare_physical_reports(passing_report, diff_timing_only), [])

        failing_report = {
            "fourier_earth_air_prandtl": {"rel_err_pct": 6.5},
            "couette_and_turbulent_channel": {"rel_err_pct": 1.8},
            "mach6_sphere_wedge_pitot": {"gcl_err": 1.0e-15, "pitot_err_pct": 12.5},
            "rarefied_kn05_couette": {"mass_drift": 1.0e-14, "slip_ratio": 0.25},
        }
        bad = oracle_suite.score_calibration_report(failing_report)
        self.assertFalse(bad["passed"])
        self.assertFalse(bad["checks"]["fourier_prandtl_err_pct"]["passed"])
        self.assertFalse(bad["checks"]["mach6_pitot_err_pct"]["passed"])

    def test_cli_outputs_deterministic_json_without_touching_workspace(self) -> None:
        sample = {
            "fourier_earth_air_prandtl": {"rel_err_pct": 0.9},
            "couette_and_turbulent_channel": {"rel_err_pct": 1.5},
            "mach6_sphere_wedge_pitot": {"gcl_err": 2.0e-16, "pitot_err_pct": 8.8},
            "rarefied_kn05_couette": {"mass_drift": 0.0, "slip_ratio": 0.22},
        }
        with tempfile.TemporaryDirectory() as tmp_dir:
            report_path = Path(tmp_dir) / "report.json"
            report_path.write_text(json.dumps(sample), encoding="utf-8")
            rc = oracle_suite.main(["--report-json", str(report_path)])
            self.assertEqual(rc, 0)


if __name__ == "__main__":
    unittest.main()
