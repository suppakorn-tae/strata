<!-- Merge policy, release handoff and runtime gates for both repositories. -->

# Nephos and Strata CI

## Local feedback

Run focused tests for the behavior you changed. Before committing, use `ci/check --quick`. It examines staged, unstaged and untracked files relative to HEAD. A clean checkout reports that nothing ran. For an already committed change, run the relevant test or the full suite.

| Change | Quick checks |
| --- | --- |
| Markdown or documentation | Local Markdown links and tracked diff whitespace |
| Planning tools | Offline picker and available plan tests |
| Rust source in crates | Formatting and locked workspace type check |
| SQL schema | SQLite suite and Nephos API validation where applicable |
| Other changes, including CI, API and contracts | Full suite |

Mixed edits combine checks. Quick mode defaults to one Cargo build job and one Rust test thread. Override with CARGO_BUILD_JOBS or RUST_TEST_THREADS. For a resource-limited full build, use `CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 ci/check`. Contract comparison options run only in full mode.

## Implemented checks

Each repository builds independently on a hosted Ubuntu runner. Run `ci/check --quick` locally while editing. The `verify` job covers pull requests, merge groups, main pushes and manual checks. Superseded PR runs cancel automatically. No path filters can skip the required job. Keep checks together while the workspace is small. Split CPU-heavy builds and browser tests into parallel jobs behind a single fail-closed verify job when those targets exist.

| Scope | Blocking checks |
| --- | --- |
| Both | Rust format, Clippy with warnings denied, locked workspace tests, in-memory SQLite constraint, referential and integrity checks |
| Strata | Recompile sources, compare the committed descriptor, test compatibility rules and compare v1 with the base revision and latest reachable stable release |
| Nephos | Recreate OpenAPI in temporary storage, validate references, roles, mutations, responses, screen IDs, SQL dependencies and RPC names against the pinned descriptor, check the pin digest and compatibility with the base revision |

Breaking v1 changes include removal, renumbering and changes to field types, oneof membership and RPC request, response or streaming shape. Introduce a new API version for incompatible changes. The descriptor checks cannot establish behavioral compatibility. Maintain the same compatibility fixtures when updating either copy of ci/wire.py.

## GitHub setup after initial push

1. Protect main in each public repository. Require pull requests, the successful verify check and resolved conversations. Block force pushes and deletion. Require an independent review when a second maintainer is available. Protect stable release tags against modification and deletion.
2. Restrict Actions to approved actions and read-only default permissions. Enable dependency alerts and secret scanning where available. Weekly Dependabot PRs cover Cargo, Python and Actions. Treat confirmed secrets and exploitable critical or high advisories as release blockers. Document exceptions with owner, expiry and mitigation.
3. Restrict environments to main. Strata uses **release** for publishing and **contract-dispatch** with DISPATCH_APP_ID and DISPATCH_APP_KEY. Install that dedicated App on suppakorn-tae/nephos-platform only with Contents write for dispatch. Nephos downloads the public release with its read-only workflow token. Store IDs as environment variables and private keys as environment secrets. Require release approval when supported. Use hosted runners and pull_request for forks. Never execute contribution code in a privileged workflow. Require approval for first-time contributors and enable private vulnerability reporting. Keep deployment credentials and self-hosted runners out of PR jobs.

## Contract delivery

Run Strata's Contract release workflow from main with a new stable vX.Y.Z tag. Validation precedes publication. The publish job tags the tested commit and packages the descriptor, proto archive and SHA256SUMS. If tag creation succeeds but upload fails, verify the tag points to the tested commit and recover the missing release from that exact revision. Never move a published tag. A failed dispatch can be retried with the Nephos Strata candidate workflow using the tag and descriptor digest.

Nephos fetches the artifact, checks the digest and compares it with the current pin. A candidate check changes no files on main. Include the green candidate run in the pin PR and use ci/update-pin. Verify the tag, digest and descriptor in review. The first real pin replaces bootstrap. Keep normal PR builds offline from the other repository. Do not ship a Nephos binary with the bootstrap pin.

## Gates to add with the corresponding runtime code

| Trigger | Required evidence |
| --- | --- |
| First backend change | Rust unit and API integration tests, generated clients compiled against the pin, schema migration from previous release, rollback or restore drill, authorization and retry tests |
| First dashboard change | Frozen pnpm install, lint, typecheck, component tests and static export. Playwright against axum covers sign-in, roles, direct reload, keyboard navigation, theme and project isolation. |
| Runtime PR | Single-node smoke with disposable data, mocked providers for untrusted runs, real gRPC interoperability against pinned and candidate versions for pin changes |
| Nightly and release | Disposable isolated Linux/KVM cluster, three voters and a worker. Exercise partition and leader loss during writes, lease fencing, stale replay, restart, rolling upgrade, image verification, device reservation, VPC recovery, backup and restore. Capture logs with secrets removed. Destroy guests, disks and credentials after every run. |
| Application release | Require green checks for the exact commit. Verify dependency advisories, locked release builds, checksums, SBOM, provenance and clean installation on Debian 13. Bundle the dashboard with Nephos. Promote tested artifacts unchanged. |

Target under 10 minutes for PR feedback. Track the 95th percentile and flaky tests. Never mask deterministic failures with retries. Use isolated caches keyed by OS, toolchain and lockfile only once dependency builds warrant them. Limit nightly runs to one cluster per repository. Never connect tests to the live homelab.

Stop rollout on quorum, data-integrity or migration failures. Preserve diagnostics and fence the affected writer. Revert an unshipped pin through a reviewed PR. For deployed code restore the previous verified artifact only when its data format is compatible. Otherwise restore the tested backup into an isolated environment, validate it and approve recovery before resuming traffic.
