<!-- Entry point for the Strata source repository. -->

# Strata

Independent infrastructure runtime for standalone and Nephos-managed clusters. This bootstrap includes the Rust contract crate, Protobuf sources, compiled descriptor, SQLite stores and CI. The daemon and CLI are still to be implemented.

Install the Rust toolchain in rust-toolchain.toml, Python 3.12+, and protoc with proto3 optional support. Set PROTOC to an absolute executable path if needed.

```sh
python3 -m venv .venv
source .venv/bin/activate
python3 -m pip install -r ci/requirements.txt
ci/check
```

Edit Protobuf under `contracts/strata/v1/`. Regenerate with `python3 ci/contract.py --update`. Review the descriptor and run `ci/check --base /path/to/released/strata.pb` before proposing changes. The descriptor includes imported types.

See [CI and releases](CI.md) and [coding standards](CODING_STANDARD.md).

## License

[GNU Affero General Public License version 3 only](LICENSE) (`AGPL-3.0-only`).
