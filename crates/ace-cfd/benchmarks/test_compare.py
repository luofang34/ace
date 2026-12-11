import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compare  # noqa: E402


class TestCompareBoundaryVerification(unittest.TestCase):
    def test_default_omitted_report_stays_unqualified(self):
        native = compare.load_boundary_verification(None, "native")
        self.assertFalse(native["qualified"])
        self.assertIn("SimpleFlux", native["reason"])

        zero_normal = compare.load_boundary_verification(None, "zero-normal-gradient")
        self.assertFalse(zero_normal["qualified"])
        self.assertIn("independent fixed-state boundary verification", zero_normal["reason"])

    def test_accepts_qualified_boundary_verification_report(self):
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "bv.json"
            path.write_text(json.dumps({
                "qualified": True,
                "max_relative_difference": 1.2e-7,
                "reason": "Controlled zero-gradient boundary residual verified",
            }))
            loaded = compare.load_boundary_verification(path, "zero-normal-gradient")
            self.assertTrue(loaded["qualified"])
            self.assertAlmostEqual(loaded["max_relative_difference"], 1.2e-7)

    def test_rejects_malformed_or_missing_metric_when_qualified(self):
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "bad.json"
            path.write_text(json.dumps({"qualified": True, "max_relative_difference": -0.1}))
            with self.assertRaises(ValueError):
                compare.load_boundary_verification(path, "native")
            path.write_text(json.dumps({"qualified": "yes"}))
            with self.assertRaises(ValueError):
                compare.load_boundary_verification(path, "native")


if __name__ == "__main__":
    unittest.main()
