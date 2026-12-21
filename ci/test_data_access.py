"""Check that direct database access stays behind typed interfaces."""
import unittest
from pathlib import Path

from data_access import violation


class DataAccessTest(unittest.TestCase):
    def test_database_boundaries(self):
        for code in ('use sqlx::Row;', 'let q = r#"select *\nfrom node_identity"#;',
                     'let q = "UPDATE node_identity SET name=?";', 'rusqlite::Connection::open(path)'):
            with self.subTest(code=code):
                self.assertTrue(violation(Path("crates/stratad/src/main.rs"), code))
                self.assertTrue(violation(Path("crates/strata-store/src/lib.rs"), code))
                self.assertIsNone(violation(Path("crates/strata-store/src/sqlite/identity.rs"), code))
        self.assertTrue(violation(Path("crates/stratad/query.sql"), ""))
        self.assertIsNone(violation(Path("crates/stratad/src/main.rs"), "store.snapshot().await?;"))

    def test_renamed_driver_and_target_dependencies(self):
        for dep in ('sqlx.workspace = true', 'db = { package="rusqlite", version="1" }'):
            manifest = "[target.'cfg(unix)'.dependencies]\n" + dep
            self.assertTrue(violation(Path("crates/stratad/Cargo.toml"), manifest))
            self.assertIsNone(violation(Path("crates/strata-store/Cargo.toml"), manifest))

    def test_workspace_alias(self):
        workspace = {"db": {"package": "sqlx", "version": "1"}}
        self.assertTrue(violation(Path("crates/stratad/Cargo.toml"),
                                  "[dependencies]\ndb.workspace = true", workspace))
