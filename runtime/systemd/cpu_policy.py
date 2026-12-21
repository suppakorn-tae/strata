"""Stage the host CPU policy for systemd on a cgroup v2 node."""
import argparse
import json
from pathlib import Path
from tempfile import NamedTemporaryFile


SLICES = {
    "control_plane_cpu_weight": ("control.slice", 300),
    "system_cpu_weight": ("system.slice", 200),
    "workload_cpu_weight": ("strata.slice", 100),
}


def render(policy):
    """Validate the entire policy before writing any unit files."""
    if not isinstance(policy, dict) or set(policy) - SLICES.keys():
        raise ValueError("Expected an object containing only CPU weight settings")
    files = {}
    for field, (unit, default) in SLICES.items():
        weight = policy.get(field, default)
        if type(weight) is not int or not 1 <= weight <= 10000:
            raise ValueError(f"{field} must be an integer from 1 to 10000")
        files[f"{unit}.d/50-strata-cpu.conf"] = f"[Slice]\nCPUWeight={weight}\n"
    for service in ("strata", "nephos"):
        files[f"{service}.service.d/50-strata-cpu.conf"] = "[Service]\nSlice=control.slice\n"
    return files


def install(directory, policy):
    for name, content in render(policy).items():
        target = directory / name
        target.parent.mkdir(parents=True, exist_ok=True)
        with NamedTemporaryFile(mode="w", dir=target.parent, delete=False) as out:
            out.write(content)
        staged = Path(out.name)
        staged.chmod(0o644)
        staged.replace(target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="systemd system unit directory")
    parser.add_argument("--policy", type=Path, help="JSON object of CPU weight overrides")
    args = parser.parse_args()
    try:
        install(args.directory, json.loads(args.policy.read_text()) if args.policy else {})
    except (OSError, ValueError) as error:
        parser.error(str(error))
