<!-- Entry point for the Strata source repository. -->

<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/logo/strata-logo-dark.svg">
    <img src="brand/logo/strata-logo-light.svg" alt="Strata" width="320">
  </picture>
</h1>

<p align="center">Infrastructure runtime for standalone and Nephos-managed clusters.</p>

<p align="center">
  <a href="docs/README.md">Documentation</a> ·
  <a href="docs/mvp1/README.md">Roadmap</a> ·
  <a href="AGENTS.md">Agent guide</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

## Development status

This bootstrap includes the Rust contract crate, Protobuf sources, compiled descriptor, SQLite stores and CI. The daemon and CLI are still to be implemented.

## Getting started

For local edits, run focused tests and `ci/check --quick` before committing. See [check selection](docs/CI.md#local-feedback). The setup below runs the full suite.

Install the Rust toolchain in `rust-toolchain.toml`, Python 3.12+, and protoc with proto3 optional support. Set PROTOC to an absolute executable path if needed.

```sh
python3 -m venv .venv
source .venv/bin/activate
python3 -m pip install -r ci/requirements.txt
ci/check
```

Edit Protobuf under `contracts/strata/v1/`. Regenerate with `python3 ci/contract.py --update`. Review the descriptor and run `ci/check --base /path/to/released/strata.pb` before proposing changes. The descriptor includes imported types.

## License

[GNU Affero General Public License version 3 only](LICENSE) (`AGPL-3.0-only`).
