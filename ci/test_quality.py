"""Exercise the change selector and the import graph of the checked-in descriptor."""
from pathlib import Path
import unittest

from google.protobuf.descriptor_pb2 import FileDescriptorSet

from quality import ALL_JOBS, affected_jobs, runtime_checks, scope
from wire import resolve, surface

ROOT = Path(__file__).resolve().parents[1]


class Selection(unittest.TestCase):
    def test_service_needs_its_own_integration_target(self):
        service = {"name": "server", "targets": [{"kind": ["bin"]}]}
        with self.assertRaises(SystemExit):
            runtime_checks([service], False)
        service["targets"].append({"kind": ["test"]})
        runtime_checks([service], False)

    def test_affected_jobs(self):
        cases = {
            "README.md": set(),
            "docs/a b.md": set(),
            "docs/mvp1/README.md": {"quality"},
            "tools/mvp1/tasks.py": {"quality"},
            "crates/server/src/lib.rs": {"rust"},
            "Cargo.lock": {"rust", "quality", "dependencies"},
            "contracts/strata.pb": {"rust", "quality", "contracts"},
            "database/schema.sql": {"rust", "quality"},
            "ci/check": ALL_JOBS,
            ".github/workflows/ci.yml": ALL_JOBS,
            "unknown/file": ALL_JOBS,
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                self.assertEqual(affected_jobs([Path(path)]), expected)
        mixed = [Path("crates/src/lib.rs"), Path("tools/mvp1/tasks.py"), Path("README.md")]
        self.assertEqual(affected_jobs(mixed), {"rust", "quality"})
        self.assertEqual(affected_jobs([]), ALL_JOBS)
        self.assertEqual(scope("0" * 40), ALL_JOBS)
        self.assertEqual(scope(""), ALL_JOBS)


class DescriptorGraph(unittest.TestCase):
    def setUp(self):
        self.files = FileDescriptorSet.FromString((ROOT / "contracts/strata.pb").read_bytes())
        self.common = next(f for f in self.files.file if f.name == "strata/v1/common.proto")

    def test_resolve_order_and_roundtrip(self):
        from google.protobuf.message_factory import GetMessageClass
        self.files.file.reverse()
        pool = resolve(self.files)
        workload = GetMessageClass(pool.FindMessageTypeByName("strata.v1.WorkloadSpec"))
        spec = workload(kind=1, vm={"cpu_model": "host"})
        restored = workload.FromString(spec.SerializeToString())
        self.assertEqual(restored.WhichOneof("runtime"), "vm")
        self.assertEqual(restored.vm.cpu_model, "host")

    def test_missing_import(self):
        self.common.dependency.append("missing.proto")
        with self.assertRaisesRegex(ValueError, "missing.proto"):
            surface(self.files)

    def test_duplicate_filename(self):
        self.files.file.add().CopyFrom(self.common)
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            surface(self.files)

    def test_cycle(self):
        self.common.dependency.append(self.common.name)
        with self.assertRaises(ValueError):
            surface(self.files)

    def test_unknown_type(self):
        spec = next(m for m in self.common.message_type if m.name == "WorkloadSpec")
        next(f for f in spec.field if f.name == "vm").type_name = ".strata.v1.Missing"
        with self.assertRaisesRegex(ValueError, "Invalid descriptor"):
            surface(self.files)
