"""Exercise the tag job locally without creating a GitHub release."""
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from release_assets import stage_python_wheels, verify_assets
from release_files import checksum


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
