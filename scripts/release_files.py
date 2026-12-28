"""Local archive utilities shared by source and binary package checks."""
import gzip
import hashlib
import pathlib
import shutil
import tarfile
import zipfile


def checksum(archive):
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.with_name(archive.name + ".sha256").write_bytes(
        f"{digest}  {archive.name}\n".encode("ascii")
    )
    return digest


def tar_gz(stage, archive):
    # Keep local account names, timestamps and filesystem permissions out of releases.
    def normalize(member):
        if not (member.isdir() or member.isfile()):
            raise ValueError(f"Unexpected archive member: {member.name}")
        member.uid = member.gid = member.mtime = 0
        member.uname = member.gname = ""
        member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
        return member

    with archive.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as packed:
            packed.add(stage, arcname=stage.name, filter=normalize)


def pack_cli(root, executable, target, version, temp):
    """Stage an executable and its documentation, then verify every extracted file."""
    name = f"bulkcrawl-local-{version}-{target}"
    stage = pathlib.Path(temp) / name
    stage.mkdir()
    windows = "-windows-" in target
    binary = "bulkcrawl.exe" if windows else "bulkcrawl"
    shutil.copyfile(executable, stage / binary)
    if not windows:
        (stage / binary).chmod(0o755)
    shutil.copyfile(root / "docs/release-notes.md", stage / "README.md")
    for path in ["LICENSE", "THIRD_PARTY_NOTICES.md", "SECURITY.md",
                 "CHANGELOG.md", "docs/local.md", "docs/quickstart.md", "docs/rest.md", "docs/cloud.md"]:
        dest = stage / path
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / path, dest)
    shutil.copytree(root / "licenses", stage / "licenses")
    archive = pathlib.Path(temp) / (name + (".zip" if windows else ".tar.gz"))
    installed = pathlib.Path(temp) / "installed"
    if windows:
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as packed:
            for file in sorted(stage.rglob("*")):
                if file.is_file():
                    # Cargo may unpack license files with Unix epoch timestamps.
                    # ZipInfo's fixed 1980 date also makes the archive reproducible.
                    entry = zipfile.ZipInfo(file.relative_to(stage.parent).as_posix())
                    entry.compress_type = zipfile.ZIP_DEFLATED
                    entry.external_attr = 0o100644 << 16
                    with file.open("rb") as source, packed.open(entry, "w") as dest:
                        shutil.copyfileobj(source, dest)
        with zipfile.ZipFile(archive) as packed:
            packed.extractall(installed)
    else:
        tar_gz(stage, archive)
        with tarfile.open(archive) as packed:
            packed.extractall(installed, filter="data")
    extracted = installed / name
    for expected in stage.rglob("*"):
        if expected.is_file() and (extracted / expected.relative_to(stage)).read_bytes() != expected.read_bytes():
            raise ValueError(f"Archive differs from staged file: {expected.name}")
    return archive, extracted / binary
