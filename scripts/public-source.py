"""Export only the standalone public source. No Git init, commit, push or publish.

Positive allowlist: captures, credentials, operational scripts and development
reports cannot enter an export just because they were added to the workspace.
"""
import argparse
import hashlib
import json
import pathlib
import re
import shutil
import subprocess
import tempfile
import tomllib
from release_files import checksum, tar_gz

ROOT = pathlib.Path(__file__).resolve().parents[1]
PATTERNS = [
    "Cargo.toml", "Cargo.lock", "LICENSE", "README.md", "CONTRIBUTING.md",
    "THIRD_PARTY_NOTICES.md", "CHANGELOG.md", "SECURITY.md", ".gitignore", ".gitattributes", ".env.example",
    "src/**", "core/src/**", "core/Cargo.toml", "core/Cargo.lock", "core/bulkparse-formats.json",
    "core/THIRD_PARTY_NOTICES.md", "licenses/**", "vendor/chromiumoxide/**",
    "local/Cargo.toml", "local/src/**", "local/tests/integration.py", "local/tests/rest.py",
    "bindings/node/Cargo.toml", "bindings/node/build.rs", "bindings/node/build.mjs",
    "bindings/node/src/**", "bindings/node/index.cjs", "bindings/node/index.d.ts",
    "bindings/node/hooks.cjs", "bindings/node/package.json",
    "bindings/node/api.cjs", "bindings/node/api.d.ts",
    "bindings/python/Cargo.toml", "bindings/python/build.rs", "bindings/python/pyproject.toml",
    "bindings/python/src/**", "bindings/python/python/**/*.py", "bindings/python/python/bulkcrawl/py.typed",
    "examples/stream.cjs", "examples/stream.py", "examples/loopback.rs", "examples/real_http.rs",
    "docs/local.md", "docs/quickstart.md", "docs/releases.md", "docs/release-notes.md", "docs/bindings.md",
    "docs/extraction.md", "docs/assets/bulkgrid-icon.png", "docs/assets/bulkcrawl-hero.png",
    "docs/assets/hero-prompt.txt", "docs/assets/README.md",
    # Only the Bulkcrawl workloads and measurement data are public.
    "benchmarks/scale/README.md",
    "benchmarks/scale/stream.py",
    "benchmarks/scale/regression.py",
    "benchmarks/scale/regression_test.py",
    "benchmarks/scale/Dockerfile",
    "benchmarks/scale/Dockerfile.dockerignore",
    "benchmarks/scale/site.rs",
    "benchmarks/scale/macos-2026-12-27-memory.json",
    "benchmarks/scale/real/run.rs",
    "benchmarks/scale/real/regions.json",
    "benchmarks/scale/real/memory.md",
    "benchmarks/scale/real/memory-2026-12-27.json",
    "benchmarks/comparison/README.md",
    "benchmarks/comparison/live.md",
    "benchmarks/comparison/live_scores.py",
    "benchmarks/comparison/seccomp.json",
    "benchmarks/comparison/results/performance.csv",
    "benchmarks/comparison/results/2026-12-23-sites.csv",
    "benchmarks/comparison/results/2026-12-23-automatic-sessions.csv",
    "benchmarks/comparison/results/2026-12-23-automatic-phrases.csv",
    "tests/*-contract.json", "tests/certificates/expected.json", "tests/http-crawl.test.cjs",
    "tests/bindings.test.cjs", "tests/browser.test.cjs", "tests/http.test.cjs",
    "tests/public_source_test.py", "scripts/release_files.py",
    "tests/release_assets_test.py", "scripts/release_assets.py", "scripts/registry.py", "scripts/publishing.py",
    "scripts/public-source.py", "scripts/local-package-check.py", "scripts/license-audit.py",
    "scripts/package-check.py", "scripts/python-package-check.py", "scripts/package_smoke.py",
    "scripts/sdk-check.py", "docs/rust.md",
    "docs/rest.md", "docs/cloud.md",
    "tests/node-serverless.cjs", "scripts/check-linux-node.py", "tests/node-client.cjs", "tests/python_client.py", "tests/transport.rs", "tests/sdk-types.ts",
    ".github/workflows/unit-tests.yml", ".github/workflows/release.yml",
]
SECRET = re.compile(rb"(?:AKIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{30,}|-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----)")


def files():
    selected = set()
    for pattern in PATTERNS:
        matched = False
        for path in ROOT.glob(pattern + "/*" if pattern.endswith("/**") else pattern):
            relative = path.relative_to(ROOT)
            if any(part in {"target", ".git", "__pycache__"} for part in relative.parts):
                continue
            if path.is_symlink() or any(parent.is_symlink() for parent in path.parents if parent != ROOT):
                raise ValueError(f"Symlink not allowed in public export: {relative}")
            if not path.is_file() or path.name == ".DS_Store":
                continue
            if (path.suffix.lower() in {".node", ".so", ".pyc", ".pyd", ".log", ".key", ".pem", ".dll", ".exe", ".dylib"}
                    or (relative.as_posix() != ".env.example" and any(part.lower().startswith(".env") for part in relative.parts))):
                raise ValueError(f"Private/generated file selected: {relative}")
            if SECRET.search(path.read_bytes()):
                # Print the filename only, never the detected value.
                raise ValueError(f"Potential secret in public source: {relative}")
            selected.add(relative)
            matched = True
        if not matched:
            raise ValueError(f"Required public source is missing: {pattern}")
    return sorted(selected)


def release_version():
    versions = {
        manifest: tomllib.loads((ROOT / manifest).read_text(encoding="utf-8"))["package"]["version"]
        for manifest in ["Cargo.toml", "core/Cargo.toml", "local/Cargo.toml",
                         "bindings/node/Cargo.toml", "bindings/python/Cargo.toml"]
    }
    versions["node"] = json.loads((ROOT / "bindings/node/package.json").read_bytes())["version"]
    versions["python"] = tomllib.loads((ROOT / "bindings/python/pyproject.toml").read_text(encoding="utf-8"))["project"]["version"]
    versions["openapi"] = json.loads((ROOT / "local/src/openapi.json").read_bytes())["info"]["version"]
    if len(set(versions.values())) != 1:
        raise ValueError(f"Inconsistent public package versions: {versions}")
    return versions["Cargo.toml"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--output", type=pathlib.Path, help="Create a new source directory here")
    mode.add_argument("--check", action="store_true", help="Validate selection without exporting")
    mode.add_argument("--verify", action="store_true", help="Compare selected files with this export's manifest")
    args = parser.parse_args()
    selected = files()
    version = release_version()
    if (ROOT / ".git").exists():
        tracked = subprocess.check_output(["git", "ls-files", "-z"], cwd=ROOT).decode().split("\0")
        # A forced Git add can bypass ignore rules. Check private tooling
        # against the same selection used for the source archive.
        public = {p.as_posix() for p in selected}
        protected = ("reports/", "captures/", "profiles/", "private/", "docker/",
                     "benchmarks/", "scripts/", "tests/", "core/tests/", "core/examples/",
                     "local/tests/", "release-source/", "dist/")
        forbidden = [p for p in tracked if p and p not in public and (
            p.startswith(protected) or pathlib.Path(p).name.startswith(".env")
        )]
        if forbidden:
            raise ValueError("Private paths are tracked; remove them from the public tree/history before release: " + ", ".join(forbidden))
    if args.check or args.verify:
        if args.verify:
            expected = json.loads((ROOT / "SOURCE_MANIFEST.json").read_bytes())
            actual = {p.as_posix(): hashlib.sha256((ROOT / p).read_bytes()).hexdigest() for p in selected}
            changed = sorted(k for k in expected.keys() | actual.keys() if expected.get(k) != actual.get(k))
            if changed:
                raise ValueError(f"Public source differs from manifest: {changed}")
        print(json.dumps({"version": version, "selectedFiles": len(selected), "knownSecretPatterns": "passed",
                          "manifestVerified": args.verify, "published": False}))
        return
    name = f"bulkcrawl-{version}-source"
    with tempfile.TemporaryDirectory(prefix="bulkcrawl-public-") as temp:
        stage = args.output.resolve() if args.output else pathlib.Path(temp) / name
        stage.mkdir(parents=True, exist_ok=False)
        manifest = {}
        for relative in selected:
            source = ROOT / relative
            target = stage / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            target.chmod(0o644)
            manifest[relative.as_posix()] = hashlib.sha256(target.read_bytes()).hexdigest()
        (stage / "SOURCE_MANIFEST.json").write_bytes((json.dumps(manifest, indent=2) + "\n").encode())
        if args.output:
            print(json.dumps({"directory": str(stage), "files": len(selected), "published": False}))
        else:
            out = ROOT / "dist"
            out.mkdir(exist_ok=True)
            archive = out / (name + ".tar.gz")
            tar_gz(stage, archive)
            digest = checksum(archive)
            print(json.dumps({"archive": str(archive), "sha256": digest, "files": len(selected), "published": False}))


if __name__ == "__main__":
    main()
