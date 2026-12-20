"""Regression checks for local change selection."""
from pathlib import Path
import unittest
from quick import select


class Selection(unittest.TestCase):
    def test_clean(self):
        self.assertEqual(select([]), set())

    def test_docs_and_planner(self):
        paths = map(Path, ["AGENTS.md", "docs/design/architecture.tex", "tools/mvp1/next.py"])
        self.assertEqual(select(paths), {"docs", "plan"})

    def test_combined_changes(self):
        paths = map(Path, ["crates/server/src/lib.rs", "database/schema.sql"])
        self.assertEqual(select(paths), {"rust", "schema"})

    def test_full_fallback(self):
        for path in ["Cargo.lock", "crates/server/Cargo.toml", "contracts/strata.pb",
                     "api/nephos-api.yaml", "ci/check", "new-package/main.py"]:
            with self.subTest(path=path):
                self.assertEqual(select([Path("README.md"), Path(path)]), {"full"})


if __name__ == "__main__":
    unittest.main()
