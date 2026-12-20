"""Enforce license and severity policy on an OSV-Scanner v2 JSON report."""
import json
import math
from pathlib import Path
import subprocess
import sys
import tomllib


ROOT = Path(__file__).resolve().parents[1]


def workspace_licenses():
    """Only unpublished members with an unambiguous local Cargo.lock entry qualify."""
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1"],
        cwd=ROOT))
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    sources = {}
    for entry in lock["package"]:
        sources.setdefault((entry["name"], entry["version"]), []).append(entry.get("source"))
    result = {}
    for pkg in metadata["packages"]:
        key = (pkg["name"], pkg["version"])
        if (pkg["id"] in metadata["workspace_members"] and pkg["source"] is None
                and pkg["publish"] == [] and sources.get(key) == [None]):
            result[key] = pkg["license"]
    return result


def local_license(source, package, licenses):
    # OSV runs in a container and can emit absolute or repository-relative paths.
    path = Path(source.get("path", ""))
    if path not in (Path("Cargo.lock"), Path("/github/workspace/Cargo.lock"), ROOT / "Cargo.lock"):
        return None
    if package.get("ecosystem") != "crates.io":
        return None
    return licenses.get((package["name"], package.get("version")))


def check(report, failed, licenses=None):
    packages = [(source.get("source", {}), item)
                for source in report["results"] for item in source["packages"]]
    allowed = report["experimental_config"]["licenses"]["allowlist"]
    if not packages or not allowed:
        raise ValueError("Missing package inventory or license review")
    blocked = []
    findings = 0
    verified = 0
    for source, item in packages:
        name = item["package"]["name"]
        for license_id in item.get("license_violations", []):
            if license_id == "UNKNOWN":
                declared = local_license(source, item["package"], licenses or {})
                if declared and declared in allowed:
                    print(f"Verified {name} from the workspace manifest: {declared}")
                    verified += 1
                    continue
            blocked.append(f"{name}: license {license_id}")
        groups = item.get("groups", [])
        if item.get("vulnerabilities") and not groups:
            blocked.append(f"{name}: missing vulnerability groups")
        for group in groups:
            findings += 1
            score = group["max_severity"]
            ids = ", ".join(group["ids"])
            # Unscored advisories need review as well.
            if not score or not math.isfinite(float(score)) or not 0 < float(score) < 7:
                blocked.append(f"{name}: {ids} (severity {score or 'unknown'})")
            else:
                print(f"Advisory for {name}: {ids} (severity {score})")
    if blocked:
        raise ValueError("\n".join(blocked))
    if failed and not (findings or verified):
        raise ValueError("OSV failed without a matching finding")
    print(f"Checked {len(packages)} package records, {findings} advisory groups")


if __name__ == "__main__":
    path = Path(sys.argv[1])
    if not path.is_file():
        raise SystemExit("No OSV report. Inspect the scan step for errors.")
    try:
        check(json.loads(path.read_text()), sys.argv[2] != "success", workspace_licenses())
    except ValueError as exc:
        raise SystemExit(str(exc)) from exc
