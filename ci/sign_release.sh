#!/usr/bin/env bash
# Run from the directory containing the release binaries.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
openssl pkey -in <(printf '%s' "$SIGNING_KEY") -pubout -out strata-release.pem
fingerprint=$(sha256sum strata-release.pem | cut -d' ' -f1)
[[ "$fingerprint" == "$RELEASE_KEY_SHA256" ]] || { echo 'Unexpected signing key' >&2; exit 1; }
python3 "$here/render_installer.py" "$TAG" strata-release.pem > install.sh
sha256sum -- * > ../SHA256SUMS
mv ../SHA256SUMS .
sha256sum --check SHA256SUMS
openssl pkeyutl -sign -rawin -inkey <(printf '%s' "$SIGNING_KEY") -in SHA256SUMS -out SHA256SUMS.sig
openssl pkeyutl -verify -rawin -pubin -inkey strata-release.pem -in SHA256SUMS -sigfile SHA256SUMS.sig
