# Preparing a release

## Public and private source

Export the standalone project into a new directory:

```sh
python3 scripts/public-source.py --output /path/to/new/bulkcrawl
```

The export uses a positive allowlist. It checks for missing inputs, inconsistent
package versions, symlinks, private environment files, generated binaries and
common literal secret patterns. It creates `SOURCE_MANIFEST.json` with hashes
of the exported files. Reports, live captures,
proxy credentials, private deployment/benchmark scripts and browser profiles
are excluded. No Git repository is created and nothing is published.

The public benchmark files include Bulkcrawl's own workloads, the scoring
script and the measurements behind the README. Keep other crawler code,
comparison images, private test clients and superseded trial reports out
of the repository. When refreshing results, preserve all measured trials
and warmups for the selected cases. Update the dates, tables and tests
together. The export checks Git's index for excluded files under the
benchmark, test and tooling directories.

Use the exported directory as the public repository. Keep hosted deployment,
identity, billing, quotas and provider operations in the private platform
repository. Actual secret values belong in a secret manager or local environment.

The built-in scan is a focused check, not a guarantee that every possible secret
format is recognized. Enable GitHub secret scanning and private vulnerability
reporting when creating the repository. If importing existing Git history,
review that history separately; a clean source export contains no history.

## Verify the exact source

Keep an untouched copy for import. In a separate copy of the export, run the
commands in `CONTRIBUTING.md` with no sibling repositories. Include the Chrome
tests, the Node suite, all three installed SDKs and the strict license
inventory. Verify the manifest again before packaging.

```sh
python3 scripts/public-source.py --verify
python3 tests/public_source_test.py
python3 tests/release_assets_test.py
python3 scripts/public-source.py
cd dist
shasum -a 256 -c *.sha256
```

On Linux, `sha256sum -c *.sha256` also works. On Windows, compare each
`Get-FileHash -Algorithm SHA256` result with its checksum file.
`--verify` checks the allowlisted paths and bytes against the exported manifest.
It ignores unselected build outputs. Always export to a new directory for import.

Each package has a matching `.sha256` file. The source archive includes dependency notices and
the required upstream source bundles. The license inventory checks declared
terms, source checksums and notice presence; it does not assert legal approval
or resolve ownership questions for contributors.

## CI and release assets

`unit-tests.yml` runs the unit tests on pull requests and pushes to `main`.
New commits cancel older automatic runs on the same branch or pull request.
These checks run on Linux without building distribution archives.

`release.yml` runs on version tags and manual dispatch. The release build
uses one job per platform for the CLI and the three SDKs. Each job tests
the extracted archives, including native crawling, REST and simulated hosted
jobs. The Linux job also validates the API schema, optional CLI features
and Rust registry package. No cloud credentials are required for these checks.

The `release-*` artifacts contain the archives, checksums and test reports.
All four platforms must pass before a draft can be created. The workflow
checks the 14 archives and their SHA-256 files, installs the combined npm
package and validates the four Python wheels.

| Distribution | Archives |
| --- | ---: |
| Public source | 1 |
| Bulkcrawl CLI | 4 |
| Rust `bulkcrawl` with its local dependencies | 1 |
| Python `bulkcrawl` wheels (CPython 3.10+ stable ABI) | 4 |
| Node.js `@bulkgrid/bulkcrawl` with the native addon | 4 |

See [installation instructions](quickstart.md#install-the-sdks) for how
to use each archive.

[Performance benchmarks](../benchmarks/scale/README.md#offline-release-checks)
run locally on demand. GitHub Actions never runs them or requires benchmark
results for release.

For a server deployment, also run the [isolated container check](../benchmarks/scale/README.md#isolated-linux-container).
Record the image, architecture, CPU quota and memory limit. A hosted cold-start
claim needs separate measurements from an authorized staging revision, including
scale-from-zero latency and platform memory metrics. This check creates no cloud resources.

`release.yml` builds the allowlisted export and runs unit plus extracted-archive
browser tests on these native runners:

| Target | Runner |
| --- | --- |
| Linux x86-64, GNU libc | Ubuntu 22.04 |
| macOS Apple silicon | macOS 15 |
| macOS Intel | macOS 15 Intel |
| Windows x86-64 | Windows 2022 |

These are configured targets; a target is verified only when its job passes.
CI uses the installed Chrome for Testing application on macOS and installs Chrome
on Linux and Windows. The tests receive the executable path explicitly.
Linux ARM64 and musl are not advertised for this release. macOS signing and
notarization are not configured.

Run `release.yml` with both inputs empty to validate without publishing.
To prepare a regular GitHub release, run it on `main` with `draft_version`
set to the exact package version, e.g. `0.1.0`. After the checks pass,
the workflow creates a draft targeting the tested commit. Pushing a version
tag directly also prepares a draft. Use one method per release. Review
the assets and [release notes](release-notes.md) before publishing the draft.

## PyPI trusted publishing

Configure the [pending PyPI publisher](https://docs.pypi.org/trusted-publishers/creating-a-project-through-oidc/)
with project `bulkcrawl`, owner `bulkgrid`, repository `bulkcrawl`, workflow
`release.yml` and environment `pypi`. Restrict this environment to release tags.

After publishing the GitHub release, select its tag in the Release workflow.
Enter `0.1.0` in `pypi_version` for tag `v0.1.0` and leave `draft_version`
empty. This verifies the checksums of the published files and validates the
four tested wheels without rebuilding them. Only the isolated publishing job
receives identity token permission. It downloads the validated wheels without
checking out or executing the repository code.

## Rust and Node.js registries

Use the GitHub release assets, including their checksum files. Only publish
from a reviewed release. The working manifests are private to prevent an
accidental upload of a single-platform build or a crate with path dependencies.

The Rust archive includes the local core and the patched browser driver.
The registry builder turns both into modules, checks the dependency versions
against the lockfile and retains the license files. The Linux SDK job runs
the generated crate's tests and verifies the Cargo package.

```sh
python -m pip install "tomli-w>=1.2,<2"
cargo fetch --locked
python scripts/registry.py rust /path/to/assets 0.1.0 dist/registry-rust
cargo publish --locked --dry-run --manifest-path dist/registry-rust/Cargo.toml
```

For the first upload use `cargo login` with permission to publish a new
`bulkcrawl` crate, then run the last command without `--dry-run`.

The Release workflow assembles the four Node.js addons into one scoped npm
package. It checks that all shared files match and installs the result without
install scripts. Download the `verified-npm-package` artifact or rebuild it
from the four platform archives with the following commands.

```sh
python scripts/registry.py node /path/to/assets 0.1.0 dist/registry-node
npm publish ./dist/registry-node/bulkgrid-bulkcrawl-0.1.0.tgz --access public --dry-run
```

Sign in with an account that can publish under `@bulkgrid`. Verify the
checksum and rerun the publish command without `--dry-run` when ready.

Keep release claims tied to evidence. Deterministic fixtures verify behavior;
small live samples are diagnostics. Neither establishes universal anti-bot
success, output parity or performance superiority over other crawlers.

Runner labels and Chrome setup follow the
[GitHub runner documentation](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)
and [setup-chrome action](https://github.com/browser-actions/setup-chrome).
