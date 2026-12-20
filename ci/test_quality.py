"""Exercise the change selector and the import graph of the checked-in descriptor."""
from pathlib import Path
import unittest

from google.protobuf.descriptor_pb2 import FileDescriptorSet

from quality import docs_only, runtime_checks, scope
from wire import resolve, surface

ROOT = Path(__file__).resolve().parents[1]


class Selection(unittest.TestCase):
    def test_service_needs_its_own_integration_target(self):
        service = {"name": "server", "targets": [{"kind": ["bin"]}]}
        with self.assertRaises(SystemExit):
            runtime_checks([service], False)
        service["targets"].append({"kind": ["test"]})
        runtime_checks([service], False)

    def test_documentation_only(self):
        self.assertTrue(docs_only([Path("AGENTS.md"), Path("docs/a b.md")]))
        for extra in ["docs/script.py", "docs/mvp1/README.md", "ci/check", "tools/mvp1/README.md", "Cargo.toml"]:
            self.assertFalse(docs_only([Path("README.md"), Path(extra)]))
        self.assertFalse(docs_only([]))
        self.assertEqual(scope("0" * 40), "full")
        self.assertEqual(scope(""), "full")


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
