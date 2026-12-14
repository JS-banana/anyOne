"""Trusted main only. A candidate is immutable from upload through publication."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from release import (DIST, MANIFEST, VERSION, changes, digest, filenames, git, notes, parts,
                     require, verify)
from sparkle import REPO

API = f"repos/{REPO}"


def gh(*args, data=None):
    return subprocess.check_output(["gh", *args], text=True,
                                   input=json.dumps(data) if data is not None else None)


def api(path, method="GET", **payload):
    args = ["api", f"{API}/{path}", "--method", method]
    if payload:
        args.extend(["--input", "-"])
    return json.loads(gh(*args, data=payload or None))


def report(message):
    print(message)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a") as stream:
            print(message, file=stream)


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
    # Tags reserve a version even if a previous attempt stopped before the upload.
    tagged = git("tag", "--points-at", commit, "--list", "v*").splitlines()
    reserved = [tag[1:] for tag in tagged if VERSION.fullmatch(tag[1:])]
    require(len(reserved) <= 1, "Ambiguous release tags for this commit")
    if reserved:
        version = reserved[0]
        existing = find_release(version)
        if existing:
            if existing["draft"]:
                validate_draft(existing, version, commit)
            report(f"Existing release for {commit}: {existing['html_url']}")
            return
    else:
        tags = git("tag", "--list", "v*").splitlines()
        versions = [tag[1:] for tag in tags if VERSION.fullmatch(tag[1:])]
        floor = next(iter(changes(git("show", "HEAD:CHANGELOG.md"))))
        version = next_version(floor, versions)
    number = git("rev-list", "--count", "--first-parent", "HEAD")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a") as stream:
        print(f"version={version}\nbuild={number}", file=stream)


def releases():
    pages = json.loads(gh("api", "--paginate", "--slurp", f"{API}/releases?per_page=100"))
    return [item for page in pages for item in page]


def find_release(version):
    matches = [item for item in releases() if item["tag_name"] == f"v{version}"]
    require(len(matches) <= 1, "Multiple releases with this tag")
    return matches[0] if matches else None


def check_assets(release, directory):
    remote = release["assets"]
    expected = {p.name: "sha256:" + digest(p) for p in directory.iterdir()}
    require(len(remote) == len(expected)
            and all(a["state"] == "uploaded" and a["uploader"]["login"] == "github-actions[bot]"
                    for a in remote)
            and {a["name"]: a["digest"] for a in remote} == expected,
            "Remote assets do not match the checked release")


def asset_identity(release):
    # Downloads change counters even when no asset has been replaced.
    return sorted((a["id"], a["name"], a["digest"], a["state"]) for a in release["assets"])


def receipt(release, directory, commit):
    report(f"[anyOne {release['tag_name']}]({release['html_url']}) · {commit}\n\n"
           f"Manifest SHA256 `{digest(directory / MANIFEST)}`")


def validate_draft(release, version, commit, accepted=None):
    tag = f"v{version}"
    require(release["draft"] and release["tag_name"] == tag, "Expected an existing draft")
    require(api(f"git/ref/tags/{tag}")["object"]["sha"] == commit, "Release tag moved")
    with tempfile.TemporaryDirectory() as work:
        directory = Path(work)
        gh("release", "download", tag, "--repo", REPO, "--dir", work)
        if accepted:
            require(digest(directory / MANIFEST) == accepted, "Unaccepted manifest")
        manifest = verify(directory, commit, version, os.environ["SPARKLE_PUBLIC_ED_KEY"], sealed=True)
        require(manifest["build"] == git("rev-list", "--count", "--first-parent", commit)
                and manifest["notes"] == notes(version, commit), "Wrong source or build")
        check_assets(release, directory)
        receipt(release, directory, commit)


def draft(commit, version):
    manifest = verify(DIST, commit, version, os.environ["SPARKLE_PUBLIC_ED_KEY"], sealed=True)
    require(manifest["notes"] == notes(version, commit), "Release notes mismatch")
    if api("git/ref/heads/main")["object"]["sha"] != commit:
        report("Skipping a superseded candidate.")
        return
    tag = f"v{version}"
    ref = f"refs/tags/{tag}"
    if not git("tag", "--list", tag):
        api("git/refs", "POST", ref=ref, sha=commit)
    require(api(f"git/ref/tags/{tag}")["object"]["sha"] == commit, "Version already taken")
    require(not find_release(version), "This version already has a release. Rerun from plan.")
    body = (manifest["notes"] + "\n\n---\n\n"
            f"Apple 芯片 · macOS {manifest['minimumSystemVersion']}+ · 构建 {manifest['build']}\n\n"
            f"下载 {filenames(version)[1]}，打开后将 anyOne 拖入「应用程序」。"
            "本版使用 ad hoc 签名，未经 Apple 公证。\n\n"
            f"[源码](https://github.com/{REPO}/tree/{commit}) · "
            f"[安装与更新](https://github.com/{REPO}/blob/{commit}/docs/releasing.md)")
    created = api("releases", "POST", tag_name=tag, target_commitish=commit, name=f"anyOne {tag}",
                  draft=True, prerelease=True, make_latest="false", body=body)
    path = f"releases/{created['id']}"
    if re.fullmatch(r"untagged-[0-9a-f]+", created["tag_name"]):
        created = api(path, "PATCH", tag_name=tag)
    require(created["draft"] and created["tag_name"] == tag, "Draft tag mismatch")
    gh("release", "upload", tag, "--repo", REPO, *map(str, sorted(DIST.iterdir())))
    remote = api(path)
    check_assets(remote, DIST)
    require(remote["draft"] and remote["tag_name"] == tag, "Remote draft changed")
    receipt(remote, DIST, commit)


def publish(version, accepted):
    require(re.fullmatch("[0-9a-f]{64}", accepted), "Enter the accepted manifest SHA256")
    release = find_release(version)
    require(release and release["draft"], "No draft for this version")
    commit = git("rev-list", "-1", f"refs/tags/v{version}")
    git("merge-base", "--is-ancestor", commit, "HEAD")
    validate_draft(release, version, commit, accepted)
    for item in (r for r in releases() if not r["draft"] and not r["prerelease"]):
        tag = item["tag_name"]
        require(tag.startswith("v") and VERSION.fullmatch(tag[1:])
                and parts(version) > parts(tag[1:]), "Refusing to roll back Latest")
        git("merge-base", "--is-ancestor", f"refs/tags/{tag}", commit)
    path = f"releases/{release['id']}"
    current = api(path)
    require(current["draft"] and current["tag_name"] == release["tag_name"]
            and asset_identity(current) == asset_identity(release), "Draft changed during acceptance")
    require(api(f"git/ref/tags/v{version}")["object"]["sha"] == commit, "Release tag moved")
    api(path, "PATCH", draft=False, prerelease=False, make_latest="true")
    require(api("releases/latest")["id"] == release["id"], "Verify the Latest release on GitHub")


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
        elif command == "publish" and os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch":
            publish(version, os.environ["MANIFEST_SHA256"])
        else:
            raise ValueError("Invalid release operation")
