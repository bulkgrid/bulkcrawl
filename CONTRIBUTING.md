# Contributing to Bulkcrawl

Use stable Rust, Python 3.11+ for the test scripts, and Node.js 22.18+ if working
on the Node binding. Chrome/Chromium is needed for browser tests. No private
repository, service credentials or hosted platform is required.

## Build and test

```sh
cargo fmt --all -- --check
rustfmt --edition 2024 --check src/native.rs
cargo fmt --manifest-path core/Cargo.toml -- --check
cargo test --locked --lib
cargo test --locked --lib -- --ignored --test-threads=1
cargo test --locked -p bulkcrawl-local
cargo test --locked --manifest-path core/Cargo.toml --lib
cargo build --locked -p bulkcrawl-local
python3 local/tests/integration.py --browser
```

The integration suite uses temporary loopback HTTP/proxy fixtures, not live
websites. It exercises CLI output, MCP schemas and errors, cancellation, bounded
crawls, robots policies, network restrictions, browser actions and cleanup.
Set `BULKCRAWL_CHROME_EXECUTABLE` when Chrome is outside a standard location.
Chrome runs with its sandbox enabled.

## Performance and extraction checks

Run the [offline regression suite](benchmarks/scale/README.md#offline-release-checks)
on Linux before changing fetching, content cleaning or the browser pool.
It checks link discovery, rendered text, CPU, throughput and peak memory.
Use `--soak` for long sessions with repeated requests to the same API process.

## REST and SDK tests

Use a Python virtual environment and Node.js 22.18+ with npm. Build in a
clean copy of the public export so that only one wheel and npm archive
match the current platform.

```sh
python3 -m pip install 'maturin>=1.11,<2' 'openapi-spec-validator>=0.7,<1' 'jsonschema>=4,<5'
python3 -m openapi_spec_validator local/src/openapi.json
cargo build --locked --release -p bulkcrawl-local
cargo test --locked --no-default-features --features api --test transport
cargo check --locked --no-default-features --features native --lib
npm --prefix bindings/node run build
npm --prefix bindings/node test
python3 scripts/package-check.py
python3 scripts/python-package-check.py
python3 scripts/sdk-check.py --browser
```

The last command packages the Rust library with its local dependencies,
builds a separate Rust consumer and installs the Node and Python archives
in temporary directories. It checks TypeScript declarations and exercises
all three packages against local fixtures, a running REST server and a
simulated Bulkgrid API with test keys. No hosted account is needed.

For a narrower check, use `python3 local/tests/rest.py --browser --validate`
after building the CLI or `python3 scripts/sdk-check.py --rust-only` for the
Rust archive. The native package checks also exercise the streaming examples.

## Release preparation

```sh
python3 scripts/license-audit.py --matrix --strict
python3 scripts/public-source.py --check
python3 tests/public_source_test.py
python3 tests/release_assets_test.py
python3 scripts/local-package-check.py --browser
python3 scripts/public-source.py
```

Keep the affected Cargo lockfiles synchronized after dependency updates. Add regression
coverage for behavioral changes. Keep credentials, live captures, browser
profiles, and operational deployment settings out of source. The public source
export uses an allowlist. Add new public files to `scripts/public-source.py`
and check that `.gitignore` allows them. Keep other crawlers, comparison
adapters, private test clients and archived runs outside the public tree.
See [release instructions](docs/releases.md).
