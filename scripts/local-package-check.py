"""Build and smoke-test a local CLI/MCP archive without publishing it."""
import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import tomllib

from release_files import checksum, pack_cli

ROOT = pathlib.Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--browser", action="store_true", help="Run Chrome tests from the extracted archive")
parser.add_argument("--target", help="Optional Rust target that can run on this host")
args = parser.parse_args()
version = tomllib.loads((ROOT / "local/Cargo.toml").read_text())["package"]["version"]
host = next(line.split(": ", 1)[1] for line in subprocess.check_output(["rustc", "-vV"], text=True).splitlines() if line.startswith("host: "))
target = args.target or host
binary = "bulkcrawl.exe" if os.name == "nt" else "bulkcrawl"
build = ["cargo", "build", "--locked", "--release", "-p", "bulkcrawl-local", "--message-format=json"]
if args.target:
    build.extend(["--target", args.target])
artifacts = subprocess.check_output(build, cwd=ROOT, text=True)
[executable] = [row["executable"] for row in map(json.loads, artifacts.splitlines())
                if row.get("executable") and row["target"]["name"] == "bulkcrawl"]
if pathlib.Path(executable).name != binary:
    raise ValueError(f"Unexpected executable: {executable}")
with tempfile.TemporaryDirectory(prefix="bulkcrawl-local-package-") as temp:
    packed, installed = pack_cli(ROOT, executable, target, version, temp)
    if subprocess.check_output([installed, "--version"], text=True).strip() != f"bulkcrawl {version}":
        raise ValueError("CLI version does not match the release")
    smoke = subprocess.check_output([sys.executable, str(ROOT / "local/tests/integration.py"), "--binary", str(installed),
                                     *(["--browser"] if args.browser else [])], cwd=ROOT, text=True)
    checks = json.loads(smoke)
    archive = ROOT / "dist" / packed.name
    archive.parent.mkdir(exist_ok=True)
    shutil.copyfile(packed, archive)
report = {"archive": str(archive), "sha256": checksum(archive), "host": host, "target": target,
          "published": False, "integration": checks}
(ROOT / "reports").mkdir(exist_ok=True)
(ROOT / "reports/local-package-check.json").write_text(json.dumps(report, indent=2) + "\n")
print(json.dumps(report, indent=2))
