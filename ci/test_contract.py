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

    def test_removal(self):
        del self.service.method[0]
        with self.assertRaises(ValueError):
            compatible(self.old, self.new)


if __name__ == "__main__":
    unittest.main()
