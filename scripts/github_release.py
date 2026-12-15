"""Trusted main only. Upload by draft ID. Only the publish command creates a tag."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from release import (DIST, MANIFEST, SUMS, VERSION, changes, digest, filenames, git, notes,
                     parts, require, verify)
from sparkle import FEED, FEED_URL, RELEASES, REPO

API = f"repos/{REPO}"


def api(path, method="GET", **payload):
    args = ["gh", "api", f"{API}/{path}", "--method", method]
    if payload:
        args.extend(["--input", "-"])
    return json.loads(subprocess.check_output(args, text=True,
                                             input=json.dumps(payload) if payload else None))


def report(message):
    print(message)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a") as stream:
            print(message, file=stream)


def releases():
    pages = json.loads(subprocess.check_output([
        "gh", "api", "--paginate", "--slurp", f"{API}/releases?per_page=100"]))
    return [item for page in pages for item in page]


def version_of(item):
    tag = item["tag_name"] or ""
    # GitHub may assign a temporary name to drafts that have no git ref yet.
    if item["draft"] and re.fullmatch(r"untagged-[0-9a-f]+", tag):
        tag = (item.get("name") or "").removeprefix("anyOne ")
    return tag[1:] if tag.startswith("v") and VERSION.fullmatch(tag[1:]) else None


def next_version(floor, versions):
    highest = max(map(parts, versions), default=(-1, 0, 0))
    if parts(floor) > highest:
        return floor
    major, minor, patch = highest
    version = f"{major}.{minor}.{patch + 1}"
    require(VERSION.fullmatch(version), "Bump the minor version in CHANGELOG.md")
    return version


def plan(commit):
    if api("git/ref/heads/main")["object"]["sha"] != commit:
        report("Main has advanced. Wait for CI on the new tip.")
        return
    items = releases()
    if any(VERSION.fullmatch(t[1:]) for t in git("tag", "--points-at", commit, "--list", "v*").splitlines()):
        report("This commit already has a version tag.")
        return
    existing = [r for r in items if r["target_commitish"] == commit]
    if existing:
        require(len(existing) == 1 and version_of(existing[0]), "Ambiguous release for this commit")
        release = existing[0]
        if release["draft"]:
            validate_assets(release, version_of(release), commit)
        report(f"Existing release for {commit}: {release['html_url']}")
        return
    tags = git("tag", "--list", "v*").splitlines()
    versions = {tag[1:] for tag in tags if VERSION.fullmatch(tag[1:])}
    versions.update(v for r in items if (v := version_of(r)))
    floor = next(iter(changes(git("show", "HEAD:CHANGELOG.md"))))
    version = next_version(floor, versions)
    if version != floor:
        report(f"v{version} has no CHANGELOG entry. Review the commit title used as signed update notes.")
    number = git("rev-list", "--count", "--first-parent", "HEAD")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a") as stream:
        print(f"version={version}\nbuild={number}", file=stream)


def require_unused_tag(version):
    ref = f"tags/v{version}"
    require(not any(r["ref"] == f"refs/{ref}" for r in api(f"git/matching-refs/{ref}")),
            "Refusing to publish over an existing tag")


def check_assets(release, directory):
    remote = release["assets"]
    expected = {p.name: "sha256:" + digest(p) for p in directory.iterdir()}
    require(len(remote) == len(expected)
            and all(a["state"] == "uploaded" and a["uploader"]["login"] == "github-actions[bot]"
                    for a in remote)
            and {a["name"]: a["digest"] for a in remote} == expected,
            "Remote assets do not match the checked release")


def asset_identity(release):
    # Download counters can change even if no asset was replaced.
    return sorted((a["id"], a["name"], a["digest"], a["state"]) for a in release["assets"])


def receipt(release, directory, commit):
    report(f"[anyOne v{version_of(release)}]({release['html_url']}) · {commit}\n\n"
           f"Manifest SHA256 {digest(directory / MANIFEST)}")
    if release["draft"]:
        report(f"Private candidate only. [Verify or publish](https://github.com/{REPO}/actions/"
               "workflows/publish.yml) after testing these assets. Installed apps only see Latest.")


def download_public(asset, version, path):
    # Use the same anonymous URLs as installed apps, including the Latest redirect.
    url = FEED_URL if path.name == FEED else f"{RELEASES}/download/v{version}/{path.name}"
    for delay in (0, 3, 10, 20):
        if delay:
            time.sleep(delay)
        result = subprocess.run(["curl", "-q", "-fsSL", "--proto", "=https", "--proto-redir",
                                 "=https", "--max-time", "45", "--output", path, url],
                                env={"PATH": os.environ["PATH"]})
        if result.returncode == 0 and "sha256:" + digest(path) == asset["digest"]:
            return
    raise ValueError(f"Published download unavailable or stale: {url}. Re-run verification only.")


def validate_assets(release, version, commit, accepted=None):
    require(version_of(release) == version and release["target_commitish"] == commit,
            "Wrong release or target")
    if release["draft"]:
        require_unused_tag(version)
    assets = release["assets"]
    expected = set(filenames(version)) | {FEED, SUMS, MANIFEST}
    require(len(assets) == len(expected) and {a["name"] for a in assets} == expected,
            "Incomplete release or unexpected asset")
    with tempfile.TemporaryDirectory() as work:
        directory = Path(work)
        for asset in assets:
            path = directory / asset["name"]
            if release["draft"]:
                with path.open("xb") as output:
                    subprocess.run(["gh", "api", f"{API}/releases/assets/{asset['id']}",
                                    "-H", "Accept: application/octet-stream"], stdout=output, check=True)
            else:
                download_public(asset, version, path)
        if accepted:
            require(digest(directory / MANIFEST) == accepted, "Unaccepted manifest")
        check_assets(release, directory)
        manifest = verify(directory, commit, version, os.environ["SPARKLE_PUBLIC_ED_KEY"], sealed=True)
        require(manifest["build"] == git("rev-list", "--count", "--first-parent", commit)
                and manifest["notes"] == notes(version, commit), "Wrong source or build")
        receipt(release, directory, commit)
        return int(manifest["build"])


def draft(commit, version):
    manifest = verify(DIST, commit, version, os.environ["SPARKLE_PUBLIC_ED_KEY"], sealed=True)
    require(manifest["notes"] == notes(version, commit), "Release notes mismatch")
    if api("git/ref/heads/main")["object"]["sha"] != commit:
        report("Skipping a superseded candidate.")
        return
    require_unused_tag(version)
    require(all(version_of(item) != version for item in releases()), "Version already reserved")
    tag = f"v{version}"
    body = (manifest["notes"] + "\n\n---\n\n"
            f"Apple 芯片 · macOS {manifest['minimumSystemVersion']}+ · 构建 {manifest['build']}\n\n"
            f"下载 {filenames(version)[1]}，打开后将 anyOne 拖入「应用程序」。"
            "本版使用 ad hoc 签名，未经 Apple 公证。\n\n"
            f"[源码](https://github.com/{REPO}/tree/{commit}) · "
            f"[安装与更新](https://github.com/{REPO}/blob/{commit}/docs/releasing.md)")
    created = api("releases", "POST", tag_name=tag, target_commitish=commit, name=f"anyOne {tag}",
                  draft=True, prerelease=True, make_latest="false", body=body)
    path = f"releases/{created['id']}"
    require(created["draft"] and version_of(created) == version and created["target_commitish"] == commit,
            "Draft identity mismatch")
    for file in sorted(DIST.iterdir()):
        subprocess.run(["gh", "api", f"https://uploads.github.com/{API}/{path}/assets?name={file.name}",
                        "-H", "Content-Type: application/octet-stream", "--input", file, "--silent"], check=True)
    remote = api(path)
    check_assets(remote, DIST)
    require(remote["draft"] and version_of(remote) == version and remote["target_commitish"] == commit,
            "Remote draft changed")
    require_unused_tag(version)
    receipt(remote, DIST, commit)


def publish(version, accepted, *, confirm):
    require(re.fullmatch("[0-9a-f]{64}", accepted), "Enter the accepted manifest SHA256")
    matches = [r for r in releases() if version_of(r) == version]
    require(len(matches) == 1, "Expected exactly one release for this version")
    release = matches[0]
    commit = release["target_commitish"]
    require(re.fullmatch("[0-9a-f]{40}", commit), "Expected an exact commit")
    git("merge-base", "--is-ancestor", commit, "HEAD")
    if not release["draft"]:
        # A previous run may have published successfully but lost the response.
        verify_latest(release, version, commit, accepted)
        return
    build = validate_assets(release, version, commit, accepted)
    for item in (r for r in releases() if not r["draft"] and not r["prerelease"]):
        previous = version_of(item)
        require(previous and parts(version) > parts(previous), "Refusing to roll back Latest")
        git("merge-base", "--is-ancestor", f"refs/tags/v{previous}", commit)
        require(build > int(git("rev-list", "--count", "--first-parent", f"refs/tags/v{previous}")),
                "Sparkle requires a higher build number")
    path = f"releases/{release['id']}"
    current = api(path)
    require(current["draft"] and current["target_commitish"] == commit and version_of(current) == version
            and asset_identity(current) == asset_identity(release), "Draft changed during acceptance")
    require_unused_tag(version)
    if not confirm:
        report(f"Verified private draft v{version} ({build}). No tag or release was published.")
        return
    tag = f"v{version}"
    api(path, "PATCH", tag_name=tag, target_commitish=commit, draft=False, prerelease=False, make_latest="true")
    verify_latest(release, version, commit, accepted)


def verify_latest(release, version, commit, accepted):
    tag = f"v{version}"
    latest = api("releases/latest")
    require(latest["id"] == release["id"] and latest["tag_name"] == tag
            and not latest["draft"] and not latest["prerelease"]
            and asset_identity(latest) == asset_identity(release)
            and api(f"commits/{tag}")["sha"] == commit, "Published release mismatch. Inspect immediately.")
    validate_assets(latest, version, commit, accepted)
    report(f"Verified the [public update feed]({FEED_URL}) and downloads for {tag}.")
    if not latest.get("immutable"):
        report("::warning::Published assets are not frozen. Review repository release settings.")
    else:
        report(f"Verified immutable release {tag} and its assets at {commit}.")


if __name__ == "__main__":
    require(os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_REF") == "refs/heads/main"
            and os.environ.get("GITHUB_EVENT_NAME") in {"push", "workflow_dispatch"}, "Trusted main only")
    head = git("rev-parse", "HEAD")
    require(head == os.environ["GITHUB_SHA"], "Checkout is not the CI commit")
    command = sys.argv[1]
    if command == "plan":
        plan(head)
    else:
        version = os.environ["RELEASE_VERSION"]
        require(VERSION.fullmatch(version), "Expected version X.Y.Z")
        if command == "draft":
            draft(head, version)
        elif command in ("verify", "publish") and os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch":
            publish(version, os.environ["MANIFEST_SHA256"], confirm=command == "publish")
        else:
            raise ValueError("Invalid release operation")
