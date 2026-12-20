"""Check the generated Strata queue without depending on a Nephos checkout."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("picker", Path(__file__).with_name("next.py"))
picker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(picker)


class Picker(unittest.TestCase):
    def test_plan(self):
        seen = set()
        for key, task in picker.tasks.items():
            self.assertTrue(set(task["deps"]) <= seen, key)
            if task["repo"] == picker.repo:
                self.assertIn(f"## {key}\n", (picker.BRIEFS / task["file"]).read_text())
            seen.add(key)
        self.assertTrue(seen)

    def test_no_live_assignment_from_missing_issues(self):
        self.assertEqual(picker.choose({}, 1), [])
        self.assertTrue(picker.choose({}, 1, offline=True))
