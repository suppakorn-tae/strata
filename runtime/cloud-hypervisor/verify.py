"""Verify staged Cloud Hypervisor assets against the repository's release pins."""
import argparse
import hashlib
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent


def verify(arch, directory):
    tag = (ROOT / 'version').read_text().strip()
    if not re.fullmatch(r'v\d+\.\d+(?:\.\d+)?', tag):
        raise SystemExit('Invalid Cloud Hypervisor release tag')
    pins = {}
    for line in (ROOT / 'SHA256SUMS').read_text().splitlines():
        digest, name = line.split()
        if not re.fullmatch('[0-9a-f]{64}', digest) or name in pins:
            raise SystemExit('Invalid or duplicate checksum for ' + name)
        pins[name] = digest
    names = ('cloud-hypervisor-static', 'ch-remote-static')
    if set(pins) != {n+s for n in names for s in ('', '-aarch64')}:
        raise SystemExit('Expected both static binaries for each architecture')
    for name in names:
        asset = name + ('-aarch64' if arch == 'aarch64' else '')
        if directory is None:
            print(f'https://github.com/cloud-hypervisor/cloud-hypervisor/releases/download/{tag}/{asset}')
            continue
        with (directory / asset).open('rb') as file:
            actual = hashlib.file_digest(file, 'sha256').hexdigest()
        if actual != pins[asset]:
            raise SystemExit('Checksum mismatch for ' + asset)
        print('Verified', asset, tag)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('arch', choices=['x86_64', 'aarch64'])
    parser.add_argument('directory', nargs='?', type=Path, help='Omit to list download URLs')
    args = parser.parse_args()
    verify(args.arch, args.directory)
