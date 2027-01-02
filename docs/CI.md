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

Mixed edits combine checks. Quick mode defaults to one Cargo build job and one Rust test thread. Override with CARGO_BUILD_JOBS or RUST_TEST_THREADS. For a resource-limited full build, use `CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 ci/check`. Contract comparison options run only in the full suite or the contracts job.

## Implemented checks

For PRs, merge groups and pushes to main, `select` compares the event base with the checked-out commit. Deletions count and mixed changes combine jobs. Manual runs, empty diffs, absent base IDs, CI infrastructure changes and unrecognized paths select all applicable jobs. A failed diff fails selection. Superseded PR runs cancel automatically.

| Changed files | Parallel jobs |
| --- | --- |
| Root or docs Markdown outside the roadmap | Link check only |
| MVP roadmap or planning tools | quality |
| Rust source under crates | rust |
| Cargo manifests, lockfile or Rust toolchain | rust, quality, dependencies |
| Strata descriptor or contract sources | rust, quality, contracts |
| SQL schemas | rust, quality |
| Cloud Hypervisor pins | quality |
| Other workflow files | workflows, dependencies |

Links run in `quality` or directly in `select`. Require only `verify` in branch protection. It checks every selected result and rejects unexpected skips, failures and cancellations.

Reproduce a job locally with `ci/check --only rust`, `ci/check --only contracts` or `ci/check --only quality`. Quality covers documentation, planning, CI tests, runtime prerequisites and database checks. Contract comparison options also work with `--only contracts`.

| Scope | Blocking checks |
| --- | --- |
| Both full suites | Documentation links, offline task picker, planning and CI test discovery, Rust format and Clippy, locked tests against the embedded contracts, SQLite constraints and populated backup/restore, Protobuf import resolution and compatibility |
| Strata | Recompile the descriptor once and compare with the committed artifact, base revision and newest reachable stable vX.Y.Z tag when available. Release candidates and build metadata do not set the stable baseline. Check the Cloud Hypervisor pin inventory for both architectures. |
| Nephos | Recreate OpenAPI once. Validate document structure, embedded JSON Schemas, roles, mutations, responses, references, screen IDs, SQL dependencies and RPC names. Check the pin digest, base and candidate compatibility. Re-render local planning artifacts in temporary storage and compare them with the checkout. |
| Hosted full checks | Actionlint with ShellCheck for workflow steps, plus ShellCheck for standalone shell scripts. OSV-Scanner checks supported package sources on full runs, including existing dependencies. The policy step requires a report and rejects high, critical and unscored advisories. The SPDX allowlist in the workflow flags other licenses for review. For an unknown license in the root Cargo.lock, use the manifest license only for an exact unpublished workspace member with no external source collision. The same allowlist and advisory checks apply. Maintain Dependabot alerts for existing dependencies. |

Run `ci/check` locally in the Python environment from the README. Hosted-only steps require access to OSV and deps.dev, Go and ShellCheck. For a local workflow check install Actionlint v1.7.9 and run `actionlint` in the repository root. The Markdown-only path requires only Python and Git.

Breaking v1 changes include removal, renumbering and changes to field types, oneof membership and RPC request, response or streaming shape. Introduce a new API version for incompatible changes. The descriptor checks cannot establish behavioral compatibility. Maintain the same compatibility fixtures when updating either copy of ci/wire.py.

## GitHub setup after initial push

1. Protect main in each public repository. Require pull requests, the successful verify check and resolved conversations. Block force pushes and deletion. Require an independent review when a second maintainer is available. Protect stable release tags against modification and deletion.
2. Restrict Actions to approved actions and read-only default permissions. Enable dependency alerts and secret scanning where available. Weekly Dependabot PRs cover Cargo, Python and Actions. Treat confirmed secrets and exploitable critical or high advisories as release blockers. Document exceptions with owner, expiry and mitigation.
3. Restrict environments to main. Strata uses **release** for publishing and **contract-dispatch** with DISPATCH_APP_ID and DISPATCH_APP_KEY. Install that dedicated App on suppakorn-tae/nephos-platform only with Contents write for dispatch. Nephos downloads the public release with its read-only workflow token. Store IDs as environment variables and private keys as environment secrets. Require release approval when supported. Use hosted runners and pull_request for forks. Never execute contribution code in a privileged workflow. Require approval for first-time contributors and enable private vulnerability reporting. Keep deployment credentials and self-hosted runners out of PR jobs.

## Contract delivery

See [Strata distribution](distribution.md) for rehearsal and application publication. For contracts alone, select contract mode in the Strata release workflow from main with a new stable vX.Y.Z tag. Validation precedes publication. The publish job tags the tested commit and packages the descriptor, proto archive and SHA256SUMS. If tag creation succeeds but upload fails, verify the tag points to the tested commit and recover the missing release from that exact revision. Never move a published tag. A failed dispatch can be retried with the Nephos Strata candidate workflow using the tag and descriptor digest.

Nephos fetches the artifact, checks the digest and compares it with the current pin. A candidate check changes no files on main. Include the green candidate run in the pin PR and use ci/update-pin. Verify the tag, digest and descriptor in review. The first real pin replaces bootstrap. Keep normal PR builds offline from the other repository. Do not ship a Nephos binary with the bootstrap pin.

## Runtime activation

The contract crates exercise their embedded artifacts. When a service crate joins the workspace, add a Cargo integration test target outside the contract crates. The full suite runs these tests. Adding SQL under `database/migrations/` requires discoverable upgrade tests in `ci/test_migrations.py`. Use the last shipped schema, real migration code and populated fixtures to prove data preservation. Current backup tests exercise the bootstrap schemas only.

Nephos starts the dashboard job steps when a tracked web file appears beyond the version pin, package manifest and README. Commit the lockfile and provide `lint`, `typecheck`, `test`, `build` and `test:e2e` scripts. CI installs with frozen pnpm, requires the static export and runs the browser suite. The e2e script must provision its browser and start an isolated test server.

## Evidence to add with the corresponding runtime code

| Trigger | Required evidence |
| --- | --- |
| First backend change | Rust unit and API integration tests, generated clients compiled against the pin, schema migration from previous release, rollback or restore drill, authorization and retry tests |
| First dashboard change | Frozen pnpm install, lint, typecheck, component tests and static export. Playwright against axum covers sign-in, roles, direct reload, keyboard navigation, theme and project isolation. |
| Runtime PR | Single-node smoke with disposable data, mocked providers for untrusted runs, real gRPC interoperability against pinned and candidate versions for pin changes |
| Nightly and release | Disposable isolated Linux/KVM cluster, three voters and a worker. Exercise partition and leader loss during writes, lease fencing, stale replay, restart, rolling upgrade, image verification, device reservation, VPC recovery, backup and restore. Capture logs with secrets removed. Destroy guests, disks and credentials after every run. |
| Application release | Require green checks for the exact commit. Verify dependency advisories, locked release builds, checksums, SBOM, provenance and clean installation on Debian 13. Bundle the dashboard with Nephos. Promote tested artifacts unchanged. |

Target under 10 minutes for PR feedback. Track the 95th percentile and flaky tests. Never mask deterministic failures with retries. Use isolated caches keyed by OS, toolchain and lockfile only once dependency builds warrant them. Limit nightly runs to one cluster per repository. Never connect tests to the live homelab.

Stop rollout on quorum, data-integrity or migration failures. Preserve diagnostics and fence the affected writer. Revert an unshipped pin through a reviewed PR. For deployed code restore the previous verified artifact only when its data format is compatible. Otherwise restore the tested backup into an isolated environment, validate it and approve recovery before resuming traffic.

## Database boundary

Run `python3 ci/data_access.py` from the repository root. Hosted job selection and local Rust checks scan crate manifests and sources for direct database dependencies, SQL files and common SQL expressions outside the store adapter. Review dynamic SQL and new drivers separately because pattern matching cannot detect every form of database access.
