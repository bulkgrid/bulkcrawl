"""Verify the complete alpha asset set before a draft can be created."""
import hashlib
import re

# The Rust SDK is source. Wheels and npm archives include a platform binary.
PLATFORMS = (
    ("x86_64-unknown-linux-gnu", "linux-x64",
     r"(?:linux|manylinux(?:\d+|_\d+_\d+))_x86_64(?:\.manylinux(?:\d+|_\d+_\d+)_x86_64)*"),
    ("aarch64-apple-darwin", "darwin-arm64", r"macosx_\d+_\d+_arm64"),
    ("x86_64-apple-darwin", "darwin-x64", r"macosx_\d+_\d+_x86_64"),
    ("x86_64-pc-windows-msvc", "win32-x64", r"win_amd64"),
)


def verify_assets(directory, version):
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError("Invalid version")
    files = sorted(p for p in directory.glob("*/dist/*") if p.is_file())
    names = [p.name for p in files]
    expected = {f"bulkcrawl-{version}-{kind}.tar.gz" for kind in ("source", "rust")}
    for target, node, python in PLATFORMS:
        suffix = ".zip" if "windows" in target else ".tar.gz"
        expected.add(f"bulkcrawl-local-{version}-{target}{suffix}")
        expected.add(f"bulkgrid-bulkcrawl-{version}-{node}.tgz")
        wheel = rf"bulkcrawl-{re.escape(version)}-cp310-abi3-{python}\.whl"
        matches = [name for name in names if re.fullmatch(wheel, name)]
        if len(matches) != 1:
            raise ValueError(f"Expected one Python wheel for {target}, got {matches}")
        expected.update(matches)
    if sorted(names) != sorted(expected | {name + ".sha256" for name in expected}):
        raise ValueError("Missing, duplicate or unexpected archives or checksums")
    for p in files:
        if p.name in expected:
            digest = hashlib.sha256(p.read_bytes()).hexdigest()
            if p.with_name(p.name + ".sha256").read_bytes() != f"{digest}  {p.name}\n".encode():
                raise ValueError(f"Checksum mismatch for {p.name}")
    return files
