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

`release.yml` runs on version tags, published releases and manual dispatch. The release build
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

Run `release.yml` with both version fields empty to validate without publishing.
To prepare a regular GitHub release, run it on `main` with `draft_version`
set to the exact package version, e.g. `0.2.0`. After the checks pass,
the workflow creates a draft targeting the tested commit. Pushing a version
tag directly also prepares a draft. Use one method per release. Review
the assets and [release notes](release-notes.md) before publishing the draft.

## Automatic SDK publishing

Publish the reviewed draft as a regular GitHub release. The Release workflow
then downloads the 14 archives and their checksums, validates them and publishes
the three SDKs. Drafts, prereleases, tag pushes and branch pushes cannot trigger
registry uploads on their own. When publishing the draft also creates its tag,
the tag workflow skips the duplicate build.

Each publisher gets a separate GitHub environment and uses the verified
artifacts without checking out the repository. Only these jobs can request
identity tokens. Restrict each environment to version tags and `main` for retries.
Configure the following trusted publishers for repository `bulkgrid/bulkcrawl`
and workflow file `release.yml`.

| Registry | Package | GitHub environment | First release |
| --- | --- | --- | --- |
| [PyPI](https://docs.pypi.org/trusted-publishers/creating-a-project-through-oidc/) | `bulkcrawl` | `pypi` | Configure a pending publisher before uploading the four wheels. |
| [npm](https://docs.npmjs.com/trusted-publishers/) | `@bulkgrid/bulkcrawl` | `npm` | Grant the workflow publish access in the package settings. Complete its first trusted upload within two days of setup. |
| [crates.io](https://crates.io/docs/trusted-publishing) | `bulkcrawl` | `crates` | Use a short-lived token with permission to publish new crates for the first upload. |

For a new crate, store the token as the `CARGO_REGISTRY_TOKEN` secret in
the `crates` environment. After the first upload, add the trusted publisher
in the crate's settings, remove the secret and revoke the token. All subsequent
uploads use the [Rust authentication action](https://github.com/rust-lang/crates-io-auth-action)
even if the original secret is still present.

To retry a failed upload, run **Release** on the matching tag or on `main`
while its package version still matches. Leave `draft_version` empty, enter
the version without `v` in `publish_version` and select `crates`, `npm`, `pypi`
or `all` in `registry`. The workflow requires a public regular release with
that version. It skips matching uploads and stops on conflicting checksums.
A partially uploaded set of matching Python wheels can be resumed.

## Local Rust and Node.js package checks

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
python scripts/registry.py rust /path/to/assets 0.2.0 dist/registry-rust
cargo publish --locked --dry-run --manifest-path dist/registry-rust/Cargo.toml
```

For Linux x64 the npm addon targets glibc 2.28 with Zig and ThinLTO.
To reproduce the release build on an x86-64 Linux host with Rust and
binutils, run

```sh
python -m pip install cargo-zigbuild==0.20.1 ziglang==0.14.1
npm --prefix bindings/node run build -- --linux-x64
python scripts/check-linux-node.py bindings/node/bulkcrawl.node
```

The release workflow checks the highest glibc version imported by the
binary, then exercises the installed npm package without Chrome in the
AWS Lambda Node.js 22 image. These checks cover the Node.js addon only.

The Release workflow assembles the four Node.js addons into one scoped npm
package. It checks that all shared files match and installs the result without
install scripts. Download the `verified-npm-package` artifact or rebuild it
from the four platform archives with the following commands.

```sh
python scripts/registry.py node /path/to/assets 0.2.0 dist/registry-node
npm publish ./dist/registry-node/bulkgrid-bulkcrawl-0.2.0.tgz --access public --dry-run
```

Keep release claims tied to evidence. Deterministic fixtures verify behavior;
small live samples are diagnostics. Neither establishes universal anti-bot
success, output parity or performance superiority over other crawlers.

Runner labels and Chrome setup follow the
[GitHub runner documentation](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)
and [setup-chrome action](https://github.com/browser-actions/setup-chrome).
