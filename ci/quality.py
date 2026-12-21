"""Run repository checks and select hosted jobs from the committed diff."""
import argparse
import json
from pathlib import Path
import re
import subprocess

from data_access import check as check_data_access
from quick import links, planning


ALL_JOBS = {"rust", "quality", "contracts", "dependencies", "workflows"}


def affected_jobs(paths):
    if not paths:
        return ALL_JOBS.copy()
    jobs = set()
    for path in paths:
        top = path.parts[0]
        if path.parts[:2] in (("docs", "mvp1"), ("tools", "mvp1")):
            jobs.add("quality")
        elif path.suffix == ".md" and (len(path.parts) == 1 or top == "docs"):
            continue
        elif top == "crates" and path.suffix == ".rs":
            jobs.add("rust")
        elif path.name in ("Cargo.toml", "Cargo.lock") or path == Path("rust-toolchain.toml"):
            jobs.update(("rust", "quality", "dependencies"))
        elif top in ("contracts", "database"):
            jobs.update(("rust", "quality"))
            if top == "contracts":
                jobs.add("contracts")
        elif path.parts[:2] == ("runtime", "cloud-hypervisor"):
            jobs.add("quality")
        elif path.parts[:2] == (".github", "workflows") and path.name != "ci.yml":
            jobs.update(("workflows", "dependencies"))
        else:
            return ALL_JOBS.copy()
        if path.suffix == ".sh":
            jobs.add("workflows")
    return jobs


def scope(base):
    if not re.fullmatch(r"[0-9a-f]{40}", base) or base == "0" * 40:
        return ALL_JOBS.copy()
    # Disable rename detection so moving code into docs also counts as deleting code.
    diff = subprocess.check_output(["git", "diff", "--no-renames", "--name-only",
                                    "-z", base, "HEAD"])
    paths = [Path(p.decode()) for p in diff.split(b"\0") if p]
    return affected_jobs(paths)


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
    parser.add_argument("--base")
    parser.add_argument("--docs", action="store_true")
    args = parser.parse_args()
    check_data_access()
    if args.base is not None:
        jobs = scope(args.base)
        print(json.dumps(sorted(jobs | {"select"})))
    else:
        links()
        print("Documentation links passed.", flush=True)
        if not args.docs:
            planning()
            metadata = subprocess.check_output(
                ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"])
            runtime_checks(json.loads(metadata)["packages"], any(Path("database/migrations").rglob("*.sql")))
