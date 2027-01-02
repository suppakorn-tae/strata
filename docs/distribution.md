# Strata distribution

Run **Strata release** from main with a new stable tag such as `vX.Y.Z`. Choose one mode.

| Mode | Result |
| --- | --- |
| `rehearsal` (default) | Run validation, package all three crates and build Linux AMD64 and ARM64 workflow artifacts. No release environment, tag, registry write or Nephos notification. |
| `contract` | Publish the descriptor, proto archive and checksums on GitHub and notify Nephos. Skip binary builds and Cargo publication. |
| `application` | Build both binaries, sign checksums and publish the binaries and contracts together. Then notify Nephos and automatically publish the crates in separate jobs. |

A stable tag can only be used once. Choose application mode for a combined release. After a contract-only release, use a higher version for the next application. Rehearsal and application tags must match the workspace version. A rehearsal leaves the tag available.

## Before the first application release

Complete [release provisioning](https://github.com/suppakorn-tae/strata/issues/178) and the [application release gates](CI.md). Restrict the release environment to reviewed main deployments. Configure its secrets `RELEASE_SIGNING_KEY` (Ed25519 private key in PEM format) and `CARGO_REGISTRY_TOKEN` (limited to the target packages). Set the release environment variable `RELEASE_KEY_SHA256` to the lowercase SHA256 of the public PEM bytes produced by OpenSSL. Publish that fingerprint independently. Never put the private key in Git or issue comments.

The **Release provisioning** workflow checks presence of the three settings on main without exposing values. Its summary also reports public registry entries. Presence alone cannot prove package ownership or authorization. A protected environment can require approval before it runs.

Application releases include per-architecture SPDX inventories, GitHub provenance attestations and a signed checksum manifest covering the installer, public key, binaries, inventories and contracts. Use `gh attestation verify install.sh --repo suppakorn-tae/strata` to check the installer before executing it.

Confirm crate ownership and review first-publication permissions. Run rehearsal and inspect both artifacts. Only then set the repository Actions variable `APPLICATION_RELEASE_ENABLED` to `true`.

The workflow signs SHA256SUMS with a detached signature. Verify the public key through the trusted channel before verifying a release in a directory containing all its assets.

```sh
openssl pkeyutl -verify -rawin -pubin -inkey strata-release.pem -in SHA256SUMS -sigfile SHA256SUMS.sig
sha256sum --check SHA256SUMS
```

## Cargo publication

The source checkout retains `publish = false`. Staging copies the canonical descriptor, schemas and migration into temporary crate directories and pins local dependencies to the release version. Rehearsal unpacks the archives and restores the original manifests for local sibling resolution. Live publication runs Cargo verification per crate in dependency order, then checks a clean registry installation.

1. `strata-contracts`
2. `stratad-store` (the workspace and Rust sources keep the `strata-store` alias)
3. `stratad`

Scope the token to the three published names above. The existing `strata-store` registry package is outside this release.

If publication stops partway through, preserve the GitHub tag and verify existing registry entries against the tested revision. From a clean checkout of that revision run `python3 ci/stage_release.py "$TAG" "$RUNNER_TEMP/staged"` in a protected environment with those variables set. Run `cargo publish --locked -p PACKAGE` from the staged directory for each missing package in order. Never overwrite a release. Use a new version for corrections. Retry failed Nephos dispatch separately as described in [CI](CI.md).

## Installation

Today, build from the repository root with `cargo install --locked --path crates/stratad`. After registry publication, use `cargo install --locked stratad` for the executable only.

Application releases ship a version-pinned Linux AMD64 and ARM64 installer. Only application releases request GitHub's latest designation. After the first such release, the convenience command trusts GitHub to deliver the script.

```sh
curl -fsSL https://github.com/suppakorn-tae/strata/releases/latest/download/install.sh | sudo sh
```

To pin a release, replace `latest/download` with `download/vX.Y.Z`. For independent verification, download all release assets, check the SHA256 of `strata-release.pem` against the fingerprint from the trusted channel, use that key to verify the manifest above, then run `sudo sh install.sh`.

The script requires systemd, curl, coreutils and OpenSSL 3. It verifies the signed manifest, binary digest and version before replacing `/usr/local/bin/stratad`. It preserves existing `/etc/strata/strata.toml` and state, replaces the service unit and restarts `stratad.service`. Put overrides in a systemd drop-in. The dynamic service user needs access to any custom paths. The defaults use systemd-managed `/var/lib/strata` and `/run/strata`.

The installer writes numbered steps and the failing phase to stderr. Interactive terminals show cyan progress, green success, yellow preserved settings and red errors. Redirect stderr for plain logs or run `sudo env NO_COLOR=1 sh install.sh`. Follow daemon logs with `journalctl -u stratad.service -f`.

## Rehearsal evidence

Installer PRs and application builds boot disposable Debian 13 QEMU guests on AMD64 and ARM64. Docker prepares the disk. The guest runs its own kernel and systemd as PID 1, without network access. A local transport fixture enforces versioned asset URLs. The installer performs the real signature, digest and executable checks using a disposable signing key.

The first boot installs a baseline executable built from the same sources with a test-only 0.0.0 version. No fixture tag is created. Corrupting the candidate binary, manifest or signature must leave the baseline process and binary intact. A valid upgrade must restart the service, preserve the database inode, configuration and state, and install the exact candidate binary. The second boot must start the upgraded daemon automatically from the same disk. Both boots must emit success markers. This checks the installer lifecycle. It does not establish migration compatibility with an earlier public release.
