"""Prepare the single Rust and Node registry packages from verified release archives.

This command never uploads a package. Only run it on a trusted Bulkcrawl release.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

from release_assets import PLATFORMS
from release_files import checksum

REPO = "https://github.com/bulkgrid/bulkcrawl"


def checked(path):
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    if path.with_name(path.name + ".sha256").read_bytes() != f"{digest}  {path.name}\n".encode():
        raise ValueError(f"Checksum mismatch: {path.name}")
    return path


def rust_manifest(root):
    """Combine the two local path dependencies without publishing helper crates."""
    def read(base):
        return tomllib.loads((root / base / "Cargo.toml").read_text(encoding="utf-8"))

    sdk, engine, driver = (read(base) for base in (".", "core", "vendor/chromiumoxide"))
    deps = sdk["dependencies"]
    features = sdk["features"]
    native = features["native"]
    for name, lib in (("bulkcrawl-core", engine), ("chromiumoxide", driver)):
        local = deps.pop(name)
        if local["version"].lstrip("=") != lib["package"]["version"]:
            raise ValueError(f"Local version mismatch for {name}")
        native.remove("dep:" + name)
        for key, spec in lib["dependencies"].items():
            if key == "chromiumoxide_fetcher" and spec.get("optional"):
                continue  # Not enabled by the driver's default features.
            spec = {"version": spec} if isinstance(spec, str) else dict(spec)
            spec.pop("optional", None)
            extra = spec.pop("features", [])
            if key not in deps:
                deps[key] = dict(spec, optional=True)
            dep = deps[key]
            if {k: v for k, v in dep.items() if k not in ("features", "optional")} != spec:
                raise ValueError(f"Incompatible dependency settings for {key}")
            if dep.get("optional") and "dep:" + key not in native:
                native.append("dep:" + key)
            # Keep the optional API-only dependency graph unchanged.
            for feat in extra:
                activation = f"{key}/{feat}"
                if feat not in dep.get("features", []) and activation not in native:
                    native.append(activation)
    sdk["target"] = driver["target"]
    for target in sdk["target"].values():
        for key, dep in target["dependencies"].items():
            dep["optional"] = True
            native.append("dep:" + key)
    sdk["workspace"] = {"resolver": "2"}
    package = sdk["package"]
    package.pop("include")  # The staging directory contains only release inputs.
    package.update(repository=REPO, publish=["crates-io"])
    return sdk


def stage_rust(archives, version, destination):
    import tomli_w

    name = f"bulkcrawl-{version}-rust"
    with tempfile.TemporaryDirectory() as work:
        with tarfile.open(checked(archives / (name + ".tar.gz"))) as bundle:
            bundle.extractall(work, filter="data")
        folder = Path(work) / name
        manifest = rust_manifest(folder)
        if manifest["package"]["name"] != "bulkcrawl" or manifest["package"]["version"] != version:
            raise ValueError("Unexpected Rust package identity")
        # No nested manifests. Cargo excludes subpackages from .crate files.
        for base in ("src", "licenses", "tests", "examples", "benchmarks", "core/src",
                     "vendor/chromiumoxide/src"):
            shutil.copytree(folder / base, destination / base)
        for file in ("Cargo.lock", "README.md", "LICENSE", "THIRD_PARTY_NOTICES.md", "SECURITY.md",
                     "core/bulkparse-formats.json", "core/THIRD_PARTY_NOTICES.md",
                     "vendor/chromiumoxide/LICENSE-MIT", "vendor/chromiumoxide/LICENSE-APACHE",
                     "vendor/chromiumoxide/BULKCRAWL.patch", "vendor/chromiumoxide/BULKCRAWL_PATCH.md"):
            shutil.copyfile(folder / file, destination / file)
        (destination / "Cargo.toml").write_bytes(tomli_w.dumps(manifest).encode())
    # Preserve the source tree and relative include paths. Only qualify Rust paths
    # for the new module boundaries. The browser driver retains its local patches.
    for path in (destination / "src").rglob("*.rs"):
        text = path.read_text(encoding="utf-8")
        text = re.sub(r"(?<![:\w])(bulkcrawl_core|chromiumoxide)::", r"crate::\1::", text)
        path.write_bytes(text.encode())
    for directory, module in (("core", "bulkcrawl_core"), ("vendor/chromiumoxide", "chromiumoxide")):
        for path in (destination / directory / "src").rglob("*.rs"):
            text = path.read_text(encoding="utf-8").replace("crate::", f"crate::{module}::")
            if module == "chromiumoxide":
                text = text.replace('#[cfg(feature = "fetcher")]', '#[cfg(any())]')
                text = text.replace('#[cfg(feature = "bytes")]', '#[cfg(feature = "native")]')
                text = text.replace("use chromiumoxide::", "use bulkcrawl::chromiumoxide::")
            path.write_bytes(text.encode())
        with (destination / "src/lib.rs").open("a", encoding="utf-8", newline="\n") as lib:
            lib.write(f'\n#[cfg(feature = "native")]\n#[doc(hidden)]\n'
                      f'#[path = "../{directory}/src/lib.rs"]\npub mod {module};\n')
    lock = destination / "Cargo.lock"
    def resolved():
        return {(p["name"], p["version"], p.get("source"), p.get("checksum"))
                for p in tomllib.loads(lock.read_text())["package"]}
    before = resolved()
    subprocess.run(["cargo", "tree", "--offline", "--depth", "0"], cwd=destination, check=True)
    if resolved() != before - {p for p in before if p[0] in ("bulkcrawl-core", "chromiumoxide")}:
        raise ValueError("The registry package changed locked dependencies")


def node_archive(path, version, target):
    """Read regular files only and validate the claimed package and platform."""
    files = {}
    with tarfile.open(checked(path)) as bundle:
        for entry in bundle:
            name = entry.name.removeprefix("package/")
            if (not entry.isfile() or not entry.name.startswith("package/") or
                    set(name.split("/")) & {"", ".", ".."} or "\\" in name or ":" in name or name in files):
                raise ValueError(f"Unexpected npm member: {entry.name}")
            files[name] = bundle.extractfile(entry).read()
    package = json.loads(files.pop("package.json"))
    os_name, cpu = target.split("-")
    if (package["name"] != "@bulkgrid/bulkcrawl" or package["version"] != version
            or package.pop("os") != [os_name] or package.pop("cpu") != [cpu]
            or package.pop("private") is not True or package.pop("scripts")):
        raise ValueError(f"Unexpected npm metadata: {path.name}")
    addon = files.pop("bulkcrawl.node")
    if not addon:
        raise ValueError(f"Empty addon: {target}")
    return package, files, addon


def stage_node(archives, version, destination):
    from package_smoke import check_example

    npm = shutil.which("npm")
    if not npm:
        raise RuntimeError("npm must be installed")
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        stage = root / "package"
        common = None
        for _, target, _ in PLATFORMS:
            package, files, addon = node_archive(
                archives / f"bulkgrid-bulkcrawl-{version}-{target}.tgz", version, target)
            if common is not None and (package, files) != common:
                raise ValueError(f"SDK files differ across npm builds: {target}")
            common = (package, files)
            binary = stage / "native" / target / "bulkcrawl.node"
            binary.parent.mkdir(parents=True)
            binary.write_bytes(addon)

        # The platform archives place a single addon next to index.cjs.
        # Keep loading lazy so remote clients do not need a local binary.
        old = b"require('./bulkcrawl.node')"
        # Literal requires let Next.js trace the binary into its server output.
        cases = "".join(
            f"    case '{target}': return require('./native/{target}/bulkcrawl.node');\n"
            for _, target, _ in PLATFORMS
        )
        new = ("""(() => {
  switch (process.platform + '-' + process.arch) {
""" + cases + """    default: throw new Error('Unsupported Bulkcrawl platform: ' + process.platform + '-' + process.arch);
  }
})()""").encode()
        if files["index.cjs"].count(old) != 1:
            raise ValueError("Unexpected native addon loader")
        files["index.cjs"] = files["index.cjs"].replace(old, new)
        for name, data in files.items():
            output = stage / name
            output.parent.mkdir(exist_ok=True, parents=True)
            output.write_bytes(data)
        package["files"].remove("bulkcrawl.node")
        package["files"].append("native")
        package.update(repository={"type": "git", "url": "git+" + REPO + ".git"},
                       publishConfig={"access": "public"})
        (stage / "package.json").write_text(json.dumps(package, indent=2) + "\n", encoding="utf-8")
        [packed] = json.loads(subprocess.check_output(
            [npm, "pack", "--ignore-scripts", "--json", "--pack-destination", str(root)], cwd=stage))
        archive = root / packed["filename"]
        expected = {p.relative_to(stage).as_posix() for p in stage.rglob("*") if p.is_file()}
        with tarfile.open(archive) as bundle:
            for entry in bundle:
                name = entry.name.removeprefix("package/")
                if name not in expected or bundle.extractfile(entry).read() != (stage / name).read_bytes():
                    raise ValueError(f"Unexpected or changed npm file: {name}")
                expected.remove(name)
        if expected:
            raise ValueError(f"Missing npm files: {expected}")
        installed = root / "installed"
        installed.mkdir()
        subprocess.run([npm, "install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", str(archive)],
                       cwd=installed, check=True)
        check_example(installed, ["node"], "stream.cjs")
        destination.mkdir()
        output = destination / archive.name
        shutil.copyfile(archive, output)
        checksum(output)
        print(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("language", choices=["rust", "node"])
    parser.add_argument("archives", type=Path)
    parser.add_argument("version")
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    if args.destination.exists() or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", args.version):
        parser.error("Provide a new destination and a regular version number")
    build = stage_rust if args.language == "rust" else stage_node
    build(args.archives, args.version, args.destination)
