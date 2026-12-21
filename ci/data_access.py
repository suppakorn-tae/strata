"""Reject database access outside the SQLite adapter."""
from pathlib import Path
import re
import subprocess
import tomllib

STORE = Path("crates/strata-store")
ADAPTER = STORE / "src/sqlite"
DRIVERS = {"sqlx", "sqlx-core", "sqlx-sqlite", "rusqlite", "libsqlite3-sys",
           "sqlite", "sqlite3", "diesel", "sea-orm", "tokio-rusqlite"}
DRIVER = re.compile(r"\b(?:" + "|".join(name.replace("-", "_") for name in DRIVERS - {"sqlite"}) + r")\b|(?<!::)\bsqlite\s*::")
SQL = re.compile(
    r'\b(?:select\s+[^";]+?\s+from|insert(?:\s+or\s+\w+)?\s+into|replace\s+into|'
    r'delete\s+from|update\s+\S+\s+set|(?:create|alter|drop)\s+(?:table|index|view)|pragma)\b',
    re.IGNORECASE,
)


def has_driver(table, workspace=None):
    for key, value in table.items():
        if key in ("dependencies", "build-dependencies", "dev-dependencies"):
            for name, spec in value.items():
                package = spec.get("package", name) if isinstance(spec, dict) else name
                if isinstance(spec, dict) and spec.get("workspace"):
                    inherited = (workspace or {}).get(name, {})
                    if isinstance(inherited, dict):
                        package = inherited.get("package", name)
                if package in DRIVERS:
                    return True
        elif isinstance(value, dict) and has_driver(value, workspace):
            return True
    return False


def violation(path, source, workspace=None):
    if path.parts[0] == "crates" and not path.is_relative_to(ADAPTER):
        if path.name == "Cargo.toml" and path != STORE / "Cargo.toml":
            if has_driver(tomllib.loads(source), workspace):
                return "Database dependencies belong to strata-store"
        if path.suffix == ".sql" or (path.suffix == ".rs" and
                                     (DRIVER.search(source) or SQL.search(source))):
            return "Move database access into strata-store/src/sqlite"
    return None


def check():
    files = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others",
                                     "--exclude-standard", "--", "crates"])
    workspace = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["dependencies"]
    errors = []
    for name in files.decode().split("\0"):
        path = Path(name)
        if not path.is_file() or path.suffix not in {".rs", ".sql", ".toml"}:
            continue
        reason = violation(path, path.read_text(), workspace)
        if reason:
            errors.append(f"{path}: {reason}")
    if errors:
        raise SystemExit("\n".join(errors))


if __name__ == "__main__":
    check()
