"""Keep release candidates and unrelated tags out of the stable baseline."""
import unittest

from stable import latest, version


class Stable(unittest.TestCase):
    def test_numeric_order(self):
        self.assertEqual(latest(["v0.9.9", "v0.10.0", "v1.0.0-rc.1", "v2", "v3.0.0+build"]), "v0.10.0")
        self.assertEqual(latest(["v1.0.0-rc.1"]), "")

    def test_invalid(self):
        for tag in ("v1.0.0-rc.1", "v1.0.00", "latest", "", "v1.0.0\n"):
            with self.assertRaises(ValueError):
                version(tag)
