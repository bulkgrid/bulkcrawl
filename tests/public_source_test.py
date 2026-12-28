"""Check the real export in a temporary directory, including its second export."""
import csv
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]


def export(root, *args, success=True):
    result = subprocess.run([sys.executable, "scripts/public-source.py", *args], cwd=root,
                            text=True, capture_output=True)
    if (result.returncode == 0) != success:
        raise AssertionError(result.stderr or result.stdout)
    return json.loads(result.stdout) if success else result.stderr


class PublicSourceTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.tree = pathlib.Path(temp.name) / "standalone"
        export(ROOT, "--output", self.tree)

    def test_round_trip(self):
        tree = self.tree
        manifest = json.loads((tree / "SOURCE_MANIFEST.json").read_bytes())
        files = {f.relative_to(tree).as_posix() for f in tree.rglob("*") if f.is_file()}
        self.assertEqual(files, set(manifest) | {"SOURCE_MANIFEST.json"})
        for path in [".gitattributes", ".github/workflows/release.yml", "local/src/openapi.json",
                     ".github/workflows/unit-tests.yml", "benchmarks/scale/regression.py",
                     "benchmarks/scale/regression_test.py", "benchmarks/scale/Dockerfile",
                     "benchmarks/scale/Dockerfile.dockerignore",
                     "docs/assets/bulkgrid-icon.png", "docs/assets/bulkcrawl-hero.png",
                     "examples/loopback.rs", "benchmarks/scale/site.rs",
                     "core/src/content/parser/simple.rs", "core/src/content/parser/direct.rs",
                     "core/src/content/parser/tokens.rs", "core/src/content/diagram.rs",
                     "core/src/content/discovery.rs", "examples/real_http.rs",
                     "benchmarks/scale/macos-2026-12-27-memory.json",
                     "benchmarks/scale/real/memory.md", "benchmarks/scale/real/memory-2026-12-27.json",
                     "benchmarks/scale/real/run.rs", "benchmarks/scale/real/regions.json",
                     "benchmarks/comparison/results/2026-12-23-sites.csv",
                     "benchmarks/comparison/results/performance.csv",
                     "benchmarks/comparison/results/2026-12-23-automatic-sessions.csv",
                     "benchmarks/comparison/results/2026-12-23-automatic-phrases.csv",
                     "src/readiness.rs", "src/page_scripts/settleContent.js",
                     "local/tests/rest.py", "bindings/node/api.cjs", "bindings/node/api.d.ts",
                     "bindings/python/python/bulkcrawl/api/__init__.py",
                     "bindings/python/python/bulkcrawl/py.typed", "src/api.rs", "src/native.rs",
                     "tests/transport.rs", "tests/sdk-types.ts", "tests/node-client.cjs",
                     "tests/python_client.py", "scripts/sdk-check.py",
                     "scripts/release_assets.py", "scripts/registry.py", "tests/release_assets_test.py"]:
            self.assertIn(path, files)
        self.assertFalse(any(path.startswith("sdks/") for path in files))
        for doc in tree.rglob("*.md"):
            if doc.relative_to(tree).parts[0] in ("licenses", "vendor"):
                continue
            for link in re.findall(r'(?:\]\(|(?:href|src)=")([^")]+)', doc.read_text(encoding="utf-8")):
                relative = link.split("#", 1)[0]
                if relative and "://" not in relative:
                    target = (doc.parent / relative).resolve().relative_to(tree.resolve())
                    self.assertIn(target.as_posix(), files, f"Missing target in {doc.name}: {link}")
        self.assertFalse(any("/target/" in p or "/node_modules/" in p for p in files))
        self.assertIn(".env.example", files)
        for directory in ["reports", "profiles", "captures", "private", "dist", ".git", "target"]:
            self.assertFalse((tree / directory).exists())
        for path in [".env", "reports/sample.json", "benchmarks/comparison/results/private.json"]:
            candidate = tree / path
            candidate.parent.mkdir(exist_ok=True)
            candidate.write_text("export exclusion fixture")
        self.assertTrue(export(tree, "--verify")["manifestVerified"])
        first = export(tree)
        second = export(tree)
        self.assertEqual(first["sha256"], second["sha256"])
        path = pathlib.Path(second["archive"])
        self.assertEqual(second["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())
        with tarfile.open(path) as archive:
            members = [m for m in archive if m.isfile()]
            self.assertEqual(len(members), len(files))
            for member in members:
                relative = member.name.split("/", 1)[1]
                self.assertIn(relative, files)
                self.assertEqual(archive.extractfile(member).read(), (tree / relative).read_bytes())
                self.assertEqual((member.uid, member.gid, member.uname, member.gname), (0, 0, "", ""))

    def test_public_measurements(self):
        bench = self.tree / "benchmarks"
        compare = bench / "comparison"
        self.assertEqual(
            {p.name for p in compare.iterdir()},
            {"README.md", "live.md", "live_scores.py", "results", "seccomp.json"},
        )
        self.assertEqual({p.name for p in (compare / "results").iterdir()}, {
            "performance.csv", "2026-12-23-sites.csv", "2026-12-23-automatic-phrases.csv",
            "2026-12-23-automatic-sessions.csv",
        })
        self.assertEqual({p.relative_to(bench).as_posix() for p in bench.rglob("*.rs")},
                         {"scale/site.rs", "scale/real/run.rs"})
        for path in (self.tree / "tests").glob("*.cjs"):
            source = path.read_text(encoding="utf-8")
            self.assertNotIn("@repo/" + "crawler", source)
            self.assertNotIn("CRAWLER_" + "TEST_ENGINE", source)
        with (compare / "results/performance.csv").open(newline="", encoding="utf-8") as data:
            groups = {}
            for row in csv.DictReader(data):
                group = (row["crawler"], row["mode"], row["pages"])
                groups.setdefault(group, []).append((int(row["warmup"]), int(row["repeat"])))
                self.assertEqual(row["contentChecksPassed"], row["contentChecks"])
        self.assertEqual(len(groups), 30)
        for runs in groups.values():
            self.assertCountEqual(runs, [(1, -1), *((0, n) for n in range(5))])
        subprocess.run([sys.executable, "-B", str(compare / "live_scores.py")], check=True,
                       stdout=subprocess.PIPE)

    @unittest.skipUnless(shutil.which("git"), "requires Git")
    def test_git_excludes_private_tools(self):
        # Use a disposable repository and inert files, never the developer's index.
        def git(*args):
            return subprocess.check_output(
                ["git", "-c", f"core.excludesFile={os.devnull}", *args], cwd=self.tree
            )

        git("init", "--quiet")
        paths = ["benchmarks/comparison/worker.py", "benchmarks/scale/other/src/main.rs",
                 "benchmarks/comparison/results/old.json", "benchmarks/live/capture.py",
                 "tests/legacy-client.cjs", "docker/Dockerfile", "reports/session.json", ".env"]
        for path in paths:
            candidate = self.tree / path
            candidate.parent.mkdir(exist_ok=True, parents=True)
            candidate.write_text("test fixture", encoding="utf-8")
        visible = git("ls-files", "--others", "--exclude-standard", "-z").decode().split("\0")
        manifest = json.loads((self.tree / "SOURCE_MANIFEST.json").read_bytes())
        self.assertEqual(set(filter(None, visible)), set(manifest) | {"SOURCE_MANIFEST.json"})
        self.assertTrue(export(self.tree, "--verify")["manifestVerified"])
        git("add", "--intent-to-add", "--force", "--", paths[0])
        self.assertIn(paths[0], export(self.tree, "--check", success=False))

    def test_workflows_do_not_launch_benchmarks(self):
        workflows = self.tree / ".github/workflows"
        self.assertEqual({p.name for p in workflows.iterdir()}, {"unit-tests.yml", "release.yml"})
        for workflow in workflows.iterdir():
            self.assertNotRegex(workflow.read_text(encoding="utf-8"),
                                r"benchmarks/|regression\.(?:py|yml)|--soak|cargo bench|--example (?:loopback|real_http)")

    def test_missing_node_fixture(self):
        (self.tree / "tests/browser.test.cjs").unlink()
        self.assertIn("tests/browser.test.cjs", export(self.tree, "--check", success=False))

    def test_changed_files_and_secrets(self):
        (self.tree / "README.md").write_text("modified")
        self.assertIn("README.md", export(self.tree, "--verify", success=False))
        token = "ghp_" + "X" * 36
        (self.tree / "src/example.rs").write_text(token)
        error = export(self.tree, "--check", success=False)
        self.assertIn("Potential secret", error)
        self.assertNotIn(token, error)


if __name__ == "__main__":
    unittest.main()
