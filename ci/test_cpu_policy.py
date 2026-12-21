"""Exercise systemd policy generation without modifying the host."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "runtime/systemd/cpu_policy.py"


class CpuPolicy(unittest.TestCase):
    def test_install_and_override(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "units"
            cmd = [sys.executable, SCRIPT, root]
            subprocess.run(cmd, check=True)
            for service in ("strata", "nephos"):
                dropin = root / f"{service}.service.d/50-strata-cpu.conf"
                self.assertEqual(dropin.read_text(), "[Service]\nSlice=control.slice\n")
            for unit, weight in (("control", 300), ("system", 200), ("strata", 100)):
                dropin = root / f"{unit}.slice.d/50-strata-cpu.conf"
                self.assertEqual(dropin.read_text(), f"[Slice]\nCPUWeight={weight}\n")

            policy = Path(tmp) / "policy.json"
            cmd.extend(["--policy", policy])
            policy.write_text(json.dumps({"control_plane_cpu_weight": 10000, "workload_cpu_weight": 1}))
            subprocess.run(cmd, check=True)
            control = root / "control.slice.d/50-strata-cpu.conf"
            self.assertIn("CPUWeight=10000\n", control.read_text())
            self.assertIn("CPUWeight=1\n", (root / "strata.slice.d/50-strata-cpu.conf").read_text())
            for invalid in (0, 10001, True, 1.5, "200", None):
                policy.write_text(json.dumps({"control_plane_cpu_weight": 50, "system_cpu_weight": invalid}))
                result = subprocess.run(cmd, capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("system_cpu_weight", result.stderr)
                self.assertIn("CPUWeight=10000\n", control.read_text())
