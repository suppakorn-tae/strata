#!/usr/bin/env bash
# Build two real executables. The baseline version is a local fixture only.
set -euo pipefail
assets="$RUNNER_TEMP/assets"
mkdir -p "$assets/baseline" "$assets/candidate"
cp "stratad-linux-$ARCH" "$assets/candidate/"
(
    cd "$RUNNER_TEMP/staged/verify"
    sed -i 's/^version = ".*"$/version = "0.0.0"/' Cargo.toml
    for f in crates/*/Cargo.toml; do
        sed -i "s/version = \"=${TAG#v}\"/version = \"=0.0.0\"/g" "$f"
    done
    cargo build --offline --release -p stratad
    test "$(target/release/stratad --version)" = 'stratad 0.0.0'
    cp target/release/stratad "$assets/baseline/stratad-linux-$ARCH"
    # Restore the candidate manifests for the release SBOM.
    cp ../Cargo.lock ../Cargo.toml .
    for f in crates/*/Cargo.toml; do cp "../$f" "$f"; done
)
(
    SIGNING_KEY=$(openssl genpkey -algorithm ED25519)
    export SIGNING_KEY
    RELEASE_KEY_SHA256=$(openssl pkey -in <(printf '%s' "$SIGNING_KEY") -pubout | sha256sum | cut -d' ' -f1)
    export RELEASE_KEY_SHA256
    cd "$assets/baseline"
    TAG=v0.0.0 bash "$GITHUB_WORKSPACE/ci/sign_release.sh"
    cd "$assets/candidate"
    bash "$GITHUB_WORKSPACE/ci/sign_release.sh"
)
printf '%s\n' "$TAG" > "$assets/tag"
printf '%s\n' "$ARCH" > "$assets/arch"
bash ci/debian_installer_vm.sh "$assets"
