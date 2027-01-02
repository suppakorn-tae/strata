"""Prepare standalone packages without enabling publication in the source checkout."""
import shutil
import sys
import tomllib
from pathlib import Path

from stable import version

PACKAGES = {
    "strata-contracts": "Embedded Strata protocol descriptor and SQLite schemas",
    "strata-store": "Local storage for the Strata node daemon",
    "stratad": "Strata node daemon",
}


def stage(root, dest, tag):
    version(tag)
    release = tag[1:]
    workspace = tomllib.loads((root / "Cargo.toml").read_text())
    if workspace["workspace"]["package"]["version"] != release:
        raise ValueError("Tag must match the Cargo workspace version")
    dest.mkdir()
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
        shutil.copyfile(root / name, dest / name)
    for name, description in PACKAGES.items():
        crate = dest / "crates" / name
        shutil.copytree(root / "crates" / name, crate)
        manifest = crate / "Cargo.toml"
        content = manifest.read_text().replace(
            "publish.workspace = true",
            f'description = "{description}"\nrepository = "https://github.com/suppakorn-tae/strata"',
        )
        for dep in PACKAGES:
            path = f'path = "../{dep}"'
            content = content.replace(path, f'{path}, version = "={release}"')
        manifest.write_text(content)

    # Cargo archives only files inside each crate. Keep one canonical source in Git.
    for source, prefix, inputs in (
        ("strata-contracts/src/lib.rs", "../../../", (
            "contracts/strata.pb", "database/strata-cluster.sql", "database/strata-node.sql",
        )),
        ("strata-store/src/sqlite/node.rs", "../../../../", (
            "database/migrations/001_node_orders_and_tasks.sql",
        )),
    ):
        module = dest / "crates" / source
        content = module.read_text()
        for path in inputs:
            relative = prefix + path
            if relative not in content:
                raise ValueError(f"Missing release input reference {relative}")
            target = module.parent / Path(path).name
            shutil.copyfile(root / path, target)
            content = content.replace(relative, target.name)
        module.write_text(content)


if __name__ == "__main__":
    stage(Path(__file__).resolve().parents[1], Path(sys.argv[2]), sys.argv[1])
