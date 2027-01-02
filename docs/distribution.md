# Strata distribution

Run **Strata release** from main with a new stable tag such as `vX.Y.Z`. Choose one mode.

| Mode | Result |
| --- | --- |
| `rehearsal` (default) | Run validation, package all three crates and build Linux AMD64 and ARM64 workflow artifacts. No release environment, tag, registry write or Nephos notification. |
| `contract` | Publish the descriptor, proto archive and checksums on GitHub and notify Nephos. Skip binary builds and Cargo publication. |
| `application` | Build both binaries, sign checksums and publish the binaries and contracts together. Then notify Nephos and automatically publish the crates in separate jobs. |

A stable tag can only be used once. Choose application mode for a combined release. After a contract-only release, use a higher version for the next application. Rehearsal and application tags must match the workspace version. A rehearsal leaves the tag available.

## Before the first application release

Complete [release provisioning](https://github.com/suppakorn-tae/strata/issues/178) and the [application release gates](CI.md). Restrict the release environment to reviewed main deployments. Configure its secrets `RELEASE_SIGNING_KEY` (Ed25519 private key in PEM format) and `CARGO_REGISTRY_TOKEN` (limited to the target packages). Publish the verified public key fingerprint independently. Confirm crate ownership and review first-publication permissions. Run rehearsal and inspect both artifacts. Only then set the repository Actions variable `APPLICATION_RELEASE_ENABLED` to `true`.

The workflow signs SHA256SUMS with a detached signature. Verify the public key through the trusted channel before verifying a release in a directory containing all its assets.

```sh
openssl pkeyutl -verify -rawin -pubin -inkey public.pem -in SHA256SUMS -sigfile SHA256SUMS.sig
sha256sum --check SHA256SUMS
```

## Cargo publication

The source checkout retains `publish = false`. Staging copies the canonical descriptor, schemas and migration into temporary crate directories and pins local dependencies to the release version. Rehearsal unpacks the archives and restores the original manifests for local sibling resolution. Live publication runs Cargo verification per crate in dependency order, then checks a clean registry installation.

1. `strata-contracts`
2. `strata-store`
3. `stratad`

If publication stops partway through, preserve the GitHub tag and verify existing registry entries against the tested revision. From a clean checkout of that revision run `python3 ci/stage_release.py "$TAG" "$RUNNER_TEMP/staged"` in a protected environment with those variables set. Run `cargo publish --locked -p PACKAGE` from the staged directory for each missing package in order. Never overwrite a release. Use a new version for corrections. Retry failed Nephos dispatch separately as described in [CI](CI.md).

## Installation

Today, build from the repository root with `cargo install --locked --path crates/stratad`. After registry publication, use `cargo install --locked stratad` for the executable only.

The [Linux installer](https://github.com/suppakorn-tae/strata/issues/179) is a separate deliverable. Until it ships, releases use explicit tags and do not request the GitHub latest designation. The planned command requires a public repository and no custom domain.

```sh
curl -fsSL https://github.com/suppakorn-tae/strata/releases/latest/download/install.sh | sudo sh
```

The installer will verify the matching binary, install it at `/usr/local/bin/stratad`, configure `/etc/strata/strata.toml`, preserve `/var/lib/strata/` and enable `stratad.service`.
