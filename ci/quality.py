"""Run repository checks and select the lightweight path only for documentation PRs."""
import argparse
import json
from pathlib import Path
import re
import subprocess

from quick import links, planning


def docs_only(paths):
    return bool(paths) and all(
        p.suffix == ".md" and (len(p.parts) == 1 or p.parts[0] == "docs")
        and p.parts[:2] != ("docs", "mvp1")
        for p in paths
    )


def scope(base):
    if not re.fullmatch(r"[0-9a-f]{40}", base) or base == "0" * 40:
        return "full"
    # Disable rename detection so moving code into docs also counts as deleting code.
    diff = subprocess.check_output(["git", "diff", "--no-renames", "--name-only",
                                    "-z", base, "HEAD"])
    paths = [Path(p.decode()) for p in diff.split(b"\0") if p]
    return "docs" if docs_only(paths) else "full"


def runtime_checks(packages, migrations):
    # Contract-only workspaces have no running service or schema upgrades yet.
    runtime = [p for p in packages if p["name"] != "strata-contracts"]
    if runtime and not any("test" in target["kind"] for p in runtime for target in p["targets"]):
        raise SystemExit("Add a runtime integration test target under the service crate's tests/")
    if migrations:
        import unittest
        suite = unittest.defaultTestLoader.discover("ci", pattern="test_migrations.py")
        if suite.countTestCases():
            return
        raise SystemExit("Include ci/test_migrations.py for upgrade and data preservation checks")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--pr-base")
    parser.add_argument("--docs", action="store_true")
    args = parser.parse_args()
    if args.pr_base is not None:
        print(scope(args.pr_base))
    else:
        links()
        print("Documentation links passed.", flush=True)
        if not args.docs:
            planning()
            metadata = subprocess.check_output(
                ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"])
            runtime_checks(json.loads(metadata)["packages"], any(Path("database/migrations").rglob("*.sql")))
