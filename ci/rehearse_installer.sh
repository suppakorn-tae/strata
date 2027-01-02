#!/usr/bin/env bash
# Sign with a disposable test key. No release credentials or registry writes.
set -euo pipefail
assets="$RUNNER_TEMP/assets"
mkdir "$assets"
cp "stratad-linux-$ARCH" "$assets/"
(
    cd "$assets"
    SIGNING_KEY=$(openssl genpkey -algorithm ED25519)
    export SIGNING_KEY
    RELEASE_KEY_SHA256=$(openssl pkey -in <(printf '%s' "$SIGNING_KEY") -pubout | sha256sum | cut -d' ' -f1)
    export RELEASE_KEY_SHA256
    bash "$GITHUB_WORKSPACE/ci/sign_release.sh"
)
docker run --rm -e TAG -e ARCH -v "$assets:/assets" -v "$PWD/ci:/checks:ro" debian:13-slim \
    bash -ec 'apt-get update -qq && apt-get install -y --no-install-recommends openssl systemd && bash /checks/test_installer.sh /assets'
sudo env TAG="$TAG" ARCH="$ARCH" bash ci/test_installer.sh "$assets"
