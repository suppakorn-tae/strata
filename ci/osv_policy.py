"""Enforce license and severity policy on an OSV-Scanner v2 JSON report."""
import json
import math
from pathlib import Path
import sys


def check(report, failed):
    packages = [item for source in report["results"] for item in source["packages"]]
    if not packages or not report["experimental_config"]["licenses"]["allowlist"]:
        raise ValueError("Missing package inventory or license review")
    blocked = []
    findings = 0
    for item in packages:
        name = item["package"]["name"]
        for license_id in item.get("license_violations", []):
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
    if failed and not findings:
        raise ValueError("OSV failed without reporting an advisory")
    print(f"Checked {len(packages)} package records, {findings} advisory groups")


if __name__ == "__main__":
    path = Path(sys.argv[1])
    if not path.is_file():
        raise SystemExit("No OSV report. Inspect the scan step for errors.")
    check(json.loads(path.read_text()), sys.argv[2] != "success")
