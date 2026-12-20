"""Select the newest reachable stable contract tag and validate a proposed release."""
import re
import subprocess
import sys


def version(tag):
    if not re.fullmatch(r"v(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", tag):
        raise ValueError(f"Invalid stable tag: {tag}")
    return tuple(map(int, tag[1:].split(".")))


def latest(tags):
    stable = []
    for tag in tags:
        try:
            stable.append((version(tag), tag))
        except ValueError:
            continue
    return max(stable)[1] if stable else ""


if __name__ == "__main__":
    tags = subprocess.check_output(["git", "tag", "--merged", "HEAD"], text=True)
    current = latest(tags.splitlines())
    if len(sys.argv) > 1:
        target = version(sys.argv[1])
        if current and target <= version(current):
            raise SystemExit(f"Release must be newer than {current}")
    print(current)
