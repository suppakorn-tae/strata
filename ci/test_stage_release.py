"""Check release staging against the real workspace without writing to it."""
import tempfile
import tomllib
import unittest
from pathlib import Path

from stage_release import PACKAGES, stage

ROOT = Path(__file__).resolve().parents[1]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]


class ReleaseTests(unittest.TestCase):
    def test_invalid_tags_never_stage(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "stage"
            for tag in ("main", f"v{VERSION}-rc.1", "v9999.0.0"):
                with self.assertRaises(ValueError):
                    stage(ROOT, dest, tag)
                self.assertFalse(dest.exists())

    def test_standalone_inputs_and_pins(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "stage"
            stage(ROOT, dest, f"v{VERSION}")
            for name in PACKAGES:
                crate = dest / "crates" / name
                data = tomllib.loads((crate / "Cargo.toml").read_text())
                self.assertNotIn("publish", data["package"])
                if name == "strata-store":
                    self.assertEqual(data["package"]["name"], "stratad-store")
                for group in ("dependencies", "build-dependencies", "dev-dependencies"):
                    for dep, spec in data.get(group, {}).items():
                        if dep in PACKAGES:
                            if dep == "strata-store":
                                self.assertEqual(spec["package"], "stratad-store")
                            self.assertEqual(spec["version"], f"={VERSION}")
            for path in ("contracts/strata.pb", "database/strata-node.sql",
                         "database/strata-cluster.sql",
                         "database/migrations/001_node_orders_and_tasks.sql"):
                source = ROOT / path
                copy, = dest.rglob(source.name)
                self.assertEqual(copy.read_bytes(), source.read_bytes())
