#!/usr/bin/env bash
# Run inside the disposable staging directory. Verify the actual archive contents
# together before the sibling versions exist in the public registry.
set -euo pipefail
cargo package --workspace --locked --no-verify
mkdir -p verify/crates
cp Cargo.toml Cargo.lock verify/
for package in strata-contracts strata-store stratad; do
    dest="verify/crates/$package"
    mkdir "$dest"
    archive=$package
    if [[ "$package" == strata-store ]]; then archive=stratad-store; fi
    tar -xzf "target/package/$archive-${1#v}.crate" --strip-components=1 -C "$dest"
    # Restore local paths for the unpublished siblings.
    cp "$dest/Cargo.toml.orig" "$dest/Cargo.toml"
done
cd verify
cargo build --locked --release -p stratad
test "$(target/release/stratad --version)" = "stratad ${1#v}"
