"""Bind the installer to a single stable tag and signing public key."""
import sys
from pathlib import Path

from stable import version


def render(tag, key):
    version(tag)
    template = Path(__file__).resolve().parents[1] / "packaging/install.sh"
    return template.read_text().replace("@TAG@", tag).replace("@PUBLIC_KEY@", key.strip())


if __name__ == "__main__":
    print(render(sys.argv[1], Path(sys.argv[2]).read_text()), end="")
