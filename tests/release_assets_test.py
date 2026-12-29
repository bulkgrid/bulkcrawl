"""Exercise the tag job locally without creating a GitHub release."""
import base64
import hashlib
import io
import json
import os
import shutil
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from publishing import check_registry, plan
from registry import REPO, node_archive, rust_manifest
from release_assets import stage_python_wheels, verify_assets
from release_files import checksum, pack_cli


class PublishingTest(unittest.TestCase):
    tag = "refs/tags/v1.2.3"
    main = "refs/heads/main"
    release = {"tag_name": "v1.2.3", "prerelease": False, "draft": False, "published_at": "2026-01-01"}

    def operation(self, event, ref, release=None, **inputs):
        return plan(event, ref, "1.2.3", inputs, lambda tag: release)

    def test_builds_and_tags_cannot_authorize_uploads(self):
        self.assertEqual(self.operation("workflow_dispatch", self.main), "verify")
        self.assertEqual(self.operation("workflow_dispatch", self.main, draft_version="1.2.3"), "draft")
        self.assertEqual(self.operation("push", self.tag), "draft")
        self.assertEqual(self.operation("push", self.tag, self.release), "skip")
        self.assertEqual(self.operation("release", self.tag, self.release), "publish")
        for ref in (self.main, "refs/tags/v1.2.4", "refs/tags/v1.2.3-rc1"):
            with self.assertRaises(ValueError):
                self.operation("release", ref, self.release)

    def test_publishing_requires_matching_public_stable_release(self):
        for release in (None, dict(self.release, tag_name="v1.2.4"), dict(self.release, draft=True),
                        dict(self.release, prerelease=True), dict(self.release, published_at=None)):
            with self.assertRaises(ValueError):
                self.operation("release", self.tag, release)
            with self.assertRaises(ValueError):
                self.operation("workflow_dispatch", self.main, release, publish_version="1.2.3")

    def test_manual_retry_requires_exact_version_and_ref(self):
        def retry(ref, version="1.2.3", **kwargs):
            return self.operation("workflow_dispatch", ref, self.release, publish_version=version, **kwargs)
        for ref in (self.main, self.tag):
            self.assertEqual(retry(ref), "publish")
        for ref in ("refs/heads/feature", "refs/tags/v1.2.4"):
            with self.assertRaises(ValueError):
                retry(ref)
        with self.assertRaises(ValueError):
            retry(self.main, draft_version="1.2.3")
        with self.assertRaises(ValueError):
            retry(self.main, "1.2.4")

    def test_registry_retries_check_file_identity(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            digest = hashlib.sha256(b"package").hexdigest()
            integrity = "sha512-" + base64.b64encode(hashlib.sha512(b"package").digest()).decode()
            cases = {
                "npm": ("bulkgrid-bulkcrawl-1.2.3.tgz",
                        {"versions": {"1.2.3": {"dist": {"integrity": integrity}}}}),
                "pypi": ("sdk.whl", {"urls": [{"filename": "sdk.whl", "digests": {"sha256": digest}}]}),
                "crates": ("bulkcrawl-1.2.3.crate", {"crate": {"repository": REPO},
                           "versions": [{"num": "1.2.3", "checksum": digest, "yanked": False}]}),
            }
            for name, (file, metadata) in cases.items():
                with self.subTest(registry=name):
                    self.assertEqual(check_registry(name, "1.2.3", root, lambda url: None),
                                     "first" if name == "crates" else "publish")
                    (root / file).write_bytes(b"package")
                    self.assertEqual(check_registry(name, "1.2.3", root, lambda url: metadata), "skip")
                    (root / file).write_bytes(b"different")
                    with self.assertRaises(ValueError):
                        check_registry(name, "1.2.3", root, lambda url: metadata)

    def test_new_versions_use_trust_and_registry_errors_propagate(self):
        existing = {"crate": {"repository": REPO}, "versions": [{"num": "1.2.2"}]}
        self.assertEqual(check_registry("crates", "1.2.3", None, lambda url: existing), "publish")
        placeholder = {"versions": {"0.0.0-stage": {}}}
        self.assertEqual(check_registry("npm", "1.2.3", None, lambda url: placeholder), "publish")
        def offline(url):
            raise TimeoutError
        with self.assertRaises(TimeoutError):
            check_registry("crates", "1.2.3", None, offline)


class ReleaseAssetsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.source = self.add("ubuntu", "bulkcrawl-1.2.3-source.tar.gz")
        self.rust = self.add("sdk-ubuntu", "bulkcrawl-1.2.3-rust.tar.gz")
        for os, binary, node, wheel in (
            ("ubuntu", "x86_64-unknown-linux-gnu.tar.gz", "linux-x64",
             "manylinux_2_17_x86_64.manylinux2014_x86_64"),
            ("mac", "aarch64-apple-darwin.tar.gz", "darwin-arm64", "macosx_11_0_arm64"),
            ("intel", "x86_64-apple-darwin.tar.gz", "darwin-x64", "macosx_10_12_x86_64"),
            ("windows", "x86_64-pc-windows-msvc.zip", "win32-x64", "win_amd64"),
        ):
            self.add(os, f"bulkcrawl-local-1.2.3-{binary}")
            self.add("sdk-" + os, f"bulkgrid-bulkcrawl-1.2.3-{node}.tgz")
            path = self.add("sdk-" + os, f"bulkcrawl-1.2.3-cp310-abi3-{wheel}.whl")
            self.write_wheel(path)

    def write_wheel(self, path, name="bulkcrawl", version="1.2.3"):
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr("bulkcrawl-1.2.3.dist-info/METADATA",
                             f"Metadata-Version: 2.4\nName: {name}\nVersion: {version}\n\n")
        checksum(path)

    def add(self, job, name):
        path = self.root / ("release-" + job) / "dist" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"fixture")
        checksum(path)
        return path

    def test_rust_registry_uses_single_crate(self):
        manifest = rust_manifest(Path(__file__).resolve().parents[1])
        self.assertEqual(manifest["package"]["publish"], ["crates-io"])
        deps = manifest["dependencies"]
        self.assertFalse(any("path" in dep for dep in deps.values()))
        self.assertNotIn("bulkcrawl-core", deps)
        self.assertNotIn("chromiumoxide", deps)
        for key in ("chromiumoxide_cdp", "html5ever"):
            self.assertTrue(deps[key]["optional"])
            self.assertIn("dep:" + key, manifest["features"]["native"])
            self.assertNotIn("dep:" + key, manifest["features"]["api"])

    def test_node_archive_platform_and_paths(self):
        path = self.root / "node.tgz"
        package = {"name": "@bulkgrid/bulkcrawl", "version": "1.2.3", "scripts": {},
                   "os": ["linux"], "cpu": ["x64"], "private": True}

        def write(name):
            with tarfile.open(path, "w:gz") as bundle:
                for file, data in [("package.json", json.dumps(package).encode()),
                                   ("bulkcrawl.node", b"native"), (name, b"source")]:
                    info = tarfile.TarInfo("package/" + file)
                    info.size = len(data)
                    bundle.addfile(info, io.BytesIO(data))
            checksum(path)

        write("index.cjs")
        _, files, binary = node_archive(path, "1.2.3", "linux-x64")
        self.assertEqual(files, {"index.cjs": b"source"})
        self.assertEqual(binary, b"native")
        with self.assertRaisesRegex(ValueError, "metadata"):
            node_archive(path, "1.2.3", "darwin-arm64")
        write("../outside")
        with self.assertRaisesRegex(ValueError, "member"):
            node_archive(path, "1.2.3", "linux-x64")

    def test_windows_archive_with_epoch_license(self):
        project = Path(__file__).resolve().parents[1]
        source = self.root / "source"
        for path in ["LICENSE", "THIRD_PARTY_NOTICES.md", "SECURITY.md", "CHANGELOG.md",
                     "docs/local.md", "docs/quickstart.md", "docs/rest.md", "docs/cloud.md",
                     "docs/release-notes.md"]:
            (source / path).parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(project / path, source / path)
        license_file = source / "licenses" / "upstream.txt"
        license_file.parent.mkdir()
        license_file.write_bytes(b"upstream license")
        executable = source / "bulkcrawl.exe"
        executable.write_bytes(b"executable fixture")
        archives = []
        for timestamp in (0, 1700000000):
            os.utime(license_file, (timestamp, timestamp))
            folder = self.root / str(timestamp)
            folder.mkdir()
            archive, binary = pack_cli(source, executable, "x86_64-pc-windows-msvc", "1.2.3", folder)
            self.assertEqual(binary.read_bytes(), executable.read_bytes())
            self.assertEqual((binary.parent / "licenses/upstream.txt").read_bytes(), license_file.read_bytes())
            archives.append(archive.read_bytes())
        self.assertEqual(*archives)

    def test_complete(self):
        self.assertEqual(len(verify_assets(self.root, "1.2.3")), 28)

    def test_only_verified_wheels_are_staged(self):
        destination = self.root / "python-dist"
        wheels = {p.name: p.read_bytes() for p in self.root.rglob("*.whl")}
        self.assertEqual(len(wheels), 4)
        stage_python_wheels(self.root, "1.2.3", destination)
        self.assertEqual({p.name: p.read_bytes() for p in destination.iterdir()}, wheels)

    def test_incorrect_metadata_never_staged(self):
        destination = self.root / "python-dist"
        wheel = next(self.root.rglob("*win_amd64.whl"))
        for name, version in (("other", "1.2.3"), ("bulkcrawl", "1.2.4")):
            self.write_wheel(wheel, name, version)
            with self.assertRaisesRegex(ValueError, "Incorrect package"):
                stage_python_wheels(self.root, "1.2.3", destination)
            self.assertFalse(destination.exists())

    def test_nonportable_linux_wheel_rejected(self):
        wheel = next(self.root.rglob("*manylinux*.whl"))
        wheel.with_name(wheel.name + ".sha256").unlink()
        linux = wheel.rename(wheel.with_name("bulkcrawl-1.2.3-cp310-abi3-linux_x86_64.whl"))
        checksum(linux)
        with self.assertRaisesRegex(ValueError, "manylinux"):
            stage_python_wheels(self.root, "1.2.3", self.root / "python-dist")

    def test_extra_package(self):
        self.add("sdk-ubuntu", "obsolete-client.tgz")
        self.assertRaises(ValueError, verify_assets, self.root, "1.2.3")

    def test_duplicate_rust(self):
        self.add("sdk-mac", self.rust.name)
        self.assertRaises(ValueError, verify_assets, self.root, "1.2.3")

    def test_wrong_platform(self):
        wheel = next(self.root.rglob("*win_amd64.whl"))
        wheel.rename(wheel.with_name(wheel.name.replace("amd64", "arm64")))
        self.assertRaises(ValueError, verify_assets, self.root, "1.2.3")

    def test_wrong_version(self):
        self.assertRaises(ValueError, verify_assets, self.root, "1.2.4")
        self.assertRaises(ValueError, verify_assets, self.root, "1.2.3/extra")

    def test_missing_checksum(self):
        self.source.with_name(self.source.name + ".sha256").unlink()
        self.assertRaises(ValueError, verify_assets, self.root, "1.2.3")

    def test_corrupt_archive(self):
        self.rust.write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            verify_assets(self.root, "1.2.3")


if __name__ == "__main__":
    unittest.main()
