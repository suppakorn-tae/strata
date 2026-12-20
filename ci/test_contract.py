"""Exercise wire compatibility on mutations of the actual contract."""
import unittest
from contract import Descriptor, OUTPUT, compatible


class Compatibility(unittest.TestCase):
    def setUp(self):
        self.old = Descriptor.FromString(OUTPUT.read_bytes())
        self.new = Descriptor()
        self.new.CopyFrom(self.old)
        files = [f for f in self.new.file if f.package == "strata.v1"]
        self.field = next(field for f in files for m in f.message_type for field in m.field)
        self.service = next(service for f in files for service in f.service)

    def test_addition(self):
        rpc = self.service.method.add()
        rpc.CopyFrom(self.service.method[0])
        rpc.name = "AdditionalMethod"
        compatible(self.old, self.new)

    def test_number_change(self):
        self.field.number += 100
        with self.assertRaises(ValueError):
            compatible(self.old, self.new)

    def test_stream_change(self):
        rpc = self.service.method[0]
        rpc.server_streaming = not rpc.server_streaming
        with self.assertRaises(ValueError):
            compatible(self.old, self.new)

    def test_workload_runtime_identity(self):
        common = next(f for f in self.new.file if f.name == "strata/v1/common.proto")
        kinds = next(e for e in common.enum_type if e.name == "WorkloadKind")
        spec = next(m for m in common.message_type if m.name == "WorkloadSpec")
        for n, name in enumerate(("vm", "microvm", "container"), 1):
            value = next(v for v in kinds.value if v.number == n)
            self.assertEqual(value.name, "WORKLOAD_KIND_" + name.upper())
            field = next(f for f in spec.field if f.number == n + 19)
            self.assertEqual((field.name, field.json_name), (name, name))
            self.assertEqual(field.type_name, f".strata.v1.{name.title()}Runtime")
            self.assertTrue(field.HasField("oneof_index"))
            self.assertEqual(spec.oneof_decl[field.oneof_index].name, "runtime")
        for retired in ("orb", "spark", "cube"):
            self.assertIn(retired, spec.reserved_name)
            self.assertIn("WORKLOAD_KIND_" + retired.upper(), kinds.reserved_name)
        kinds.reserved_name.remove("WORKLOAD_KIND_ORB")
        with self.assertRaises(ValueError):
            compatible(self.old, self.new)

    def test_removal(self):
        del self.service.method[0]
        with self.assertRaises(ValueError):
            compatible(self.old, self.new)


if __name__ == "__main__":
    unittest.main()
