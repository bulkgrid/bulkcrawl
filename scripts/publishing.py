"""Select release jobs and check for registry collisions without uploading anything."""
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import tomllib
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from registry import REPO


def lookup(url, **headers):
    request = Request(url, headers={"User-Agent": f"Bulkcrawl release ({REPO})", **headers})
    try:
        with urlopen(request, timeout=30) as response:
            return json.load(response)
    except HTTPError as error:
        if error.code == 404:
            return None
        raise


def plan(event, ref, version, inputs, get_release):
    """Only a live stable release can authorize registry work."""
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("Expected a regular package version")
    tag = "v" + version
    on_tag = ref == "refs/tags/" + tag
    draft = inputs.get("draft_version")
    publish = inputs.get("publish_version")
    if event == "push" and on_tag:
        # Publishing a GitHub draft can create the tag and emit both events.
        return "skip" if get_release(tag) is not None else "draft"
    if event == "workflow_dispatch":
        if draft and publish:
            raise ValueError("Choose either draft or publish")
        if draft:
            if ref != "refs/heads/main" or draft != version:
                raise ValueError("Drafts require main and the exact package version")
            return "draft"
        if not publish:
            return "verify"
        if publish != version or not (on_tag or ref == "refs/heads/main"):
            raise ValueError("Retry on main or the matching tag with the exact version")
    elif event != "release" or not on_tag:
        raise ValueError("Unexpected event or tag")
    release = get_release(tag)
    if (not release or release["tag_name"] != tag or release["draft"] or
            release["prerelease"] or not release["published_at"]):
        raise ValueError("Expected a published regular release for the exact tag")
    return "publish"


def plan_workflow():
    env = os.environ
    version = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    repo = env["GITHUB_REPOSITORY"]

    def get_release(tag):
        return lookup(f"https://api.github.com/repos/{repo}/releases/tags/{tag}",
                      Authorization="Bearer " + env["GH_TOKEN"])

    inputs = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_bytes()).get("inputs") or {}
    mode = plan(env["GITHUB_EVENT_NAME"], env["GITHUB_REF"], version, inputs, get_release)
    registry = inputs.get("registry", "all")
    if registry not in ("all", "npm", "pypi", "crates"):
        raise ValueError("Unknown registry")
    if mode == "publish" and repo != "bulkgrid/bulkcrawl":
        raise ValueError("Only the upstream repository may publish")
    print(f"Release operation: {mode} {version} ({registry})")
    with open(env["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        print(f"mode={mode}\nversion={version}\nregistry={registry}", file=output)


def check_registry(registry, version, directory, fetch=lookup):
    """Skip identical uploads. Fail closed on version conflicts and network errors."""
    if registry == "pypi":
        metadata = fetch(f"https://pypi.org/pypi/bulkcrawl/{version}/json")
        if metadata is None:
            return "publish"
        existing = {item["filename"]: item["digests"]["sha256"] for item in metadata["urls"]}
        expected = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in directory.glob("*.whl")}
        if existing and existing.items() <= expected.items():
            return "skip" if existing == expected else "publish"
    elif registry == "npm":
        metadata = fetch("https://registry.npmjs.org/@bulkgrid%2fbulkcrawl")
        if metadata is None or version not in metadata["versions"]:
            return "publish"
        archive = directory / f"bulkgrid-bulkcrawl-{version}.tgz"
        integrity = "sha512-" + base64.b64encode(hashlib.sha512(archive.read_bytes()).digest()).decode()
        if metadata["versions"][version]["dist"]["integrity"] == integrity:
            return "skip"
    elif registry == "crates":
        metadata = fetch("https://crates.io/api/v1/crates/bulkcrawl")
        if metadata is None:
            return "first"
        if metadata["crate"]["repository"] != REPO:
            raise ValueError("The crate belongs to another repository")
        existing = next((v for v in metadata["versions"] if v["num"] == version), None)
        if existing is None:
            return "publish"
        archive = directory / f"bulkcrawl-{version}.crate"
        if not existing["yanked"] and existing["checksum"] == hashlib.sha256(archive.read_bytes()).hexdigest():
            return "skip"
    raise ValueError(f"{registry} has conflicting files for {version}")


if __name__ == "__main__":
    plan_workflow()
