# Installation

Build the CLI from a source checkout with stable Rust.

```sh
cargo build --locked --release -p bulkcrawl-local
./target/release/bulkcrawl scrape https://example.com --markdown
```

The Windows binary is `target/release/bulkcrawl.exe`. Copy the binary to a
location on PATH, or use its absolute path in your MCP configuration.

For a CLI-only worker or a build with just one server, see
[optional servers](local.md#optional-servers). Native release archives use
the default features.

## Native release archives

Choose a [release archive](https://github.com/bulkgrid/bulkcrawl/releases/latest) matching your OS and CPU. Verify
its SHA-256 against the accompanying checksum file before extracting it:

```sh
# Linux
sha256sum -c bulkcrawl-local-0.2.2-x86_64-unknown-linux-gnu.tar.gz.sha256
# macOS: use the checksum filename matching your downloaded archive
shasum -a 256 -c bulkcrawl-local-0.2.2-aarch64-apple-darwin.tar.gz.sha256
```

On Windows use `Get-FileHash <archive.zip> -Algorithm SHA256` and compare the
value with the `.sha256` file. macOS archives are not signed/notarized yet;
use a source build if your device's policy prevents running the binary.

Chrome/Chromium is installed separately and discovered automatically. To select
an executable, set `BULKCRAWL_CHROME_EXECUTABLE`. HTTP-only scraping and mapping
do not start a browser. Run `bulkcrawl --help` and read the
[CLI/MCP reference](local.md) for configuration, output and browser limits.

## HTTP server and clients

Run `bulkcrawl serve` and check `curl http://127.0.0.1:8080/health`.
Read [REST setup](rest.md) for authentication and resource limits. The
[SDK clients](cloud.md) for Rust, Python and Node.js can use the local
server or submit hosted jobs with a Bulkgrid account.

## Install the SDKs

Each language needs just one
package for native calls, a self-hosted server and Bulkgrid Cloud.
Use `cargo add bulkcrawl`, `python -m pip install bulkcrawl` or
`npm install @bulkgrid/bulkcrawl` for registry installs.

To install a release archive directly, verify its checksum first. Choose the Node or Python build for your OS and
CPU. Replace the sample filenames below with the files you downloaded.

| Language | Installation from a local archive |
| --- | --- |
| Rust | Extract `bulkcrawl-0.2.2-rust.tar.gz`, then run `cargo add --path /path/to/bulkcrawl-0.2.2-rust` in your app |
| Python 3.10+ | `python -m pip install ./bulkcrawl-0.2.2-cp310-abi3-macosx_11_0_arm64.whl` |
| Node.js 22.18+ | `npm install ./bulkgrid-bulkcrawl-0.2.2-darwin-arm64.tgz` |

The Rust archive includes its local dependencies. Keep it intact. The Rust
checkout itself is also a valid path dependency. For an API-only Rust build,
add `--no-default-features --features api` to the Cargo command.

To build Node and Python archives from a checkout, use a Python virtual
environment and run

```sh
npm --prefix bindings/node run build
python3 scripts/package-check.py
python3 -m pip install 'maturin>=1.11,<2'
python3 scripts/python-package-check.py
```

Install the archives from `dist/`. The Node entry point is
`@bulkgrid/bulkcrawl`. Python imports `bulkcrawl`. Use `BulkCrawl` for local crawling,
[self-hosted requests and hosted jobs](cloud.md).
Native streaming examples are in `examples/stream.cjs` and `examples/stream.py`.
