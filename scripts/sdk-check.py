"""Package the Rust SDK and test all three installed SDKs on loopback only."""
import argparse
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import tomllib

from release_files import checksum, tar_gz

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]


def run(*command, cwd=ROOT, env=None):
    subprocess.run(command, cwd=cwd, env=env, check=True)


def lock_dependencies(lock):
    return {(p["name"], p["version"], p.get("source"), p.get("checksum"))
            for p in tomllib.loads(lock.read_text())["package"]}


def lock_offline(folder):
    # Populate the local registry from the locked workspace on a fresh machine.
    run("cargo", "tree", "--locked", "-p", "bulkcrawl", "--depth", "0")
    # Cargo removes unused workspace dependencies. Reject any other change to
    # the resolved packages, even if a newer compatible version is cached.
    shutil.copyfile(ROOT / "Cargo.lock", folder / "Cargo.lock")
    run("cargo", "tree", "--offline", "--depth", "0", cwd=folder)
    added = lock_dependencies(folder / "Cargo.lock") - lock_dependencies(ROOT / "Cargo.lock")
    if added:
        raise RuntimeError(f"Unexpected Rust SDK dependencies: {added}")


def rust_package(work):
    # A registry .crate drops path dependencies. Keep the patched browser and
    # internal core in the archive so an alpha installation is self-contained.
    source = work / f"bulkcrawl-{VERSION}-rust"
    source.mkdir()
    files = runpy.run_path(str(ROOT / "scripts/public-source.py"))["files"]()
    for path in files:
        if path.parts[0] in {"src", "core", "vendor", "licenses"} or path.as_posix() in {
            "LICENSE", "THIRD_PARTY_NOTICES.md", "SECURITY.md", "tests/transport.rs",
            "examples/loopback.rs", "examples/real_http.rs", "benchmarks/scale/site.rs",
            "benchmarks/scale/real/run.rs", "tests/certificates/expected.json"
        } or path.match("tests/*-contract.json"):
            (source / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / path, source / path)
    shutil.copyfile(ROOT / "docs/rust.md", source / "README.md")
    manifest = (ROOT / "Cargo.toml").read_text()
    # Only the library is a workspace member in the standalone package.
    lines = [line for line in manifest.splitlines() if not line.startswith("members = ")]
    (source / "Cargo.toml").write_text("\n".join(lines) + "\n")
    lock_offline(source)
    archive = DIST / (source.name + ".tar.gz")
    tar_gz(source, archive)
    installed = work / "installed"
    shutil.unpack_archive(archive, installed, filter="data")
    return archive, installed / source.name


def rust_consumer(package, env):
    # Exercise the actual downstream path dependency, including native
    # crawling. Run the transport assertions again against the API fixtures.
    consumer = package.parent / "consumer"
    (consumer / "tests").mkdir(parents=True)
    shutil.copyfile(package / "tests/transport.rs", consumer / "tests/transport.rs")
    (consumer / "Cargo.toml").write_text(f"""
[package]
name = "bulkcrawl-sdk-test"
version = "0.0.0"
edition = "2024"
publish = false
[workspace]
[features]
default = ["native"]
native = ["bulkcrawl/native"]
[dependencies]
bulkcrawl = {{ path = "../{package.name}", default-features = false, features = ["api"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["macros", "rt"] }}
""")
    # Seed with the SDK's exact dependency closure and allow only the local test app.
    shutil.copyfile(package / "Cargo.lock", consumer / "Cargo.lock")
    run("cargo", "tree", "--offline", "--depth", "1", cwd=consumer)
    extra = lock_dependencies(consumer / "Cargo.lock") - lock_dependencies(package / "Cargo.lock")
    if extra != {("bulkcrawl-sdk-test", "0.0.0", None, None)}:
        raise RuntimeError(f"Unexpected consumer dependencies: {extra}")
    tree = subprocess.check_output(
        ["cargo", "tree", "--locked", "--no-default-features", "-e", "normal",
         "--prefix", "none"], cwd=consumer, text=True,
    )
    engines = {"bulkcrawl-core", "chromiumoxide"} & {line.split()[0] for line in tree.splitlines() if line.strip()}
    if engines:
        raise RuntimeError(f"API-only build included native engines: {engines}")
    for flags in (["--no-default-features"], []):
        run("cargo", "test", "--locked", "--test", "transport", *flags, cwd=consumer, env=env)
    return consumer / "Cargo.toml"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--rust-only", action="store_true", help="Build and check only the Rust package")
    args = parser.parse_args()
    DIST.mkdir(exist_ok=True)
    env = dict(os.environ, CARGO_TARGET_DIR=str(ROOT / "target"))
    with tempfile.TemporaryDirectory(prefix="bulkcrawl-sdks-") as tmp:
        work = Path(tmp)
        rust, installed = rust_package(work)
        manifest = rust_consumer(installed, env)
        packages = [rust]
        if not args.rust_only:
            [wheel] = DIST.glob(f"bulkcrawl-{VERSION}-*.whl")
            [node] = DIST.glob(f"bulkgrid-bulkcrawl-{VERSION}-*.tgz")
            packages.extend([wheel, node])
            npm = shutil.which("npm")
            if not npm:
                raise RuntimeError("npm is required")
            run(npm, "install", "--ignore-scripts", "--no-audit", "--no-fund", "--prefix",
                work, node, "typescript@5", cwd=work)
            shutil.copyfile(ROOT / "tests/sdk-types.ts", work / "sdk-types.ts")
            run("node", "node_modules/typescript/bin/tsc", "--strict", "--noEmit",
                "--module", "nodenext", "--target", "es2022", "sdk-types.ts", cwd=work)
            run(sys.executable, "-m", "pip", "install", "--disable-pip-version-check",
                "--target", work / "python", wheel, cwd=work)
            env["PYTHONPATH"] = str(work / "python")
            env["NODE_PATH"] = str(work / "node_modules")
            for name in ("node-client.cjs", "python_client.py"):
                shutil.copyfile(ROOT / "tests" / name, work / name)
            run(sys.executable, "local/tests/rest.py", "--sdks", "--validate",
                "--rust-manifest", manifest, "--sdk-tests", work,
                *(["--browser"] if args.browser else []),
                *(["--binary", args.binary] if args.binary else []), env=env)
        report = {"version": VERSION, "published": False, "allModes": not args.rust_only,
                  "packages": {a.name: checksum(a) for a in packages}}
        (ROOT / "reports").mkdir(exist_ok=True)
        (ROOT / "reports/sdk-check.json").write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(report))


if __name__ == "__main__":
    main()
