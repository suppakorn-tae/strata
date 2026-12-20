"""Select inexpensive local checks. The required CI suite always runs in full."""
import os
from pathlib import Path
import re
import subprocess
import sys


def changes():
    tracked = subprocess.check_output(
        ["git", "diff", "--name-only", "--no-renames", "-z", "HEAD", "--"])
    new = subprocess.check_output(
        ["git", "ls-files", "--others", "--exclude-standard", "-z"])
    return {Path(os.fsdecode(p)) for p in (tracked + new).split(b"\0") if p}


def select(paths):
    checks = set()
    for path in paths:
        top = path.parts[0]
        if top == "docs" or (len(path.parts) == 1 and path.suffix == ".md"):
            checks.add("docs")
        elif path.parts[:2] == ("tools", "mvp1"):
            checks.add("plan")
        elif top == "crates" and path.suffix == ".rs":
            checks.add("rust")
        elif top == "database" and path.suffix == ".sql":
            checks.add("schema")
        else:
            return {"full"}
    return checks


def links():
    files = [*Path(".").glob("*.md"), *Path("docs").rglob("*.md")]
    for page in files:
        for url in re.findall(r"\]\(([^)]+)\)", page.read_text()):
            target = url.split("#")[0]
            if target and not url.startswith(("https:", "http:", "mailto:")):
                if not (page.parent / target).exists():
                    raise SystemExit(f"{page} has a broken link to {target}")


def run(*args):
    print("+", *args, flush=True)
    subprocess.run(args, check=True)


def main():
    checks = select(changes())
    if not checks:
        print("No changes relative to HEAD. No checks run. Use ci/check for full verification.")
        return
    run("git", "diff", "--check", "HEAD", "--")
    if "docs" in checks or "full" in checks:
        links()
        print("Documentation links passed.")
    if "plan" in checks or "full" in checks:
        subprocess.run([sys.executable, "-B", "tools/mvp1/next.py", "--offline"],
                       stdout=subprocess.DEVNULL, check=True)
        print("Offline task picker passed.")
        if Path("tools/mvp1/test_board.py").exists():
            run(sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools/mvp1")
    if "full" in checks:
        run("ci/check")
        return
    if "schema" in checks:
        run(sys.executable, "database/schema_check.py")
        if Path("api/nephos-api.yaml").exists():
            run(sys.executable, "ci/contract.py")
    if "rust" in checks:
        run("cargo", "fmt", "--all", "--", "--check")
        run("cargo", "check", "--workspace", "--all-targets", "--all-features", "--locked")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
