#!/usr/bin/env python3
"""Build and exercise the exact Mac download, then seal it without rebuilding."""
import argparse
import base64
import json
import os
import platform
from pathlib import Path
import plistlib
import re
import secrets
import shutil
import subprocess
import tempfile
from xml.etree import ElementTree as ET
import zipfile

import sparkle
from sparkle import ROOT, digest

MANIFEST = "release-manifest.json"
SUMS = "SHA256SUMS"
DIST = ROOT / "dist"
# Keep this inventory independent of the files present in the checkout.
REQUIRED_NOTICES = (
    "anyOne-historical-MIT.txt", "ghostty-vt-MIT.txt", "highway-BSD3.txt",
    "rust-dependencies.txt", "simdutf-MIT.txt", "translate-c-MIT.txt",
    "uucode-Hoehrmann.txt", "uucode-LICENSE.txt", "uucode-Unicode.txt", "wuffs-MIT.txt",
)
HOSTED = os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
VERSION = re.compile(r"(?:0|[1-9][0-9]{0,3})(?:\.(?:0|[1-9][0-9]{0,3})){2}")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def git(*args):
    return subprocess.check_output(["git", "--no-optional-locks", *args], text=True, cwd=ROOT).strip()


def changes(text):
    entries = {}
    sections = re.split(r"^## (.+)$", text, flags=re.MULTILINE)
    for version, body in zip(sections[1::2], sections[2::2]):
        require(VERSION.fullmatch(version) and body.strip(), "Expected ## X.Y.Z and release notes")
        require(not entries or parts(version) < parts(next(reversed(entries))),
                "Changelog versions must be unique and newest first")
        entries[version] = body.strip()
    require(entries, "Missing changelog")
    return entries


def parts(version):
    return tuple(map(int, version.split(".")))


def notes(version, commit):
    entries = changes(git("show", f"{commit}:CHANGELOG.md"))
    if version in entries:
        return entries[version]
    # A normal PR merge records its human-readable title in the first body line.
    subject = git("show", "-s", "--format=%s", commit)
    if subject.startswith("Merge pull request "):
        subject = (git("show", "-s", "--format=%b", commit) or subject).splitlines()[0]
    return "- " + re.sub(r"^[a-z]+(?:\([a-z0-9./_-]+\))?!?: ", "", subject)


def filenames(version):
    require(VERSION.fullmatch(version), "Invalid release version")
    stem = f"anyOne-{version}-macos-arm64"
    return stem + ".zip", stem + ".dmg"


def verify_info(info, manifest):
    expected = sparkle.settings(manifest["publicKey"])
    expected.update(CFBundleIdentifier=sparkle.BUNDLE, CFBundleExecutable="anyOne",
                    CFBundleShortVersionString=manifest["version"], CFBundleVersion=manifest["build"],
                    LSMinimumSystemVersion=manifest["minimumSystemVersion"])
    for key, value in expected.items():
        require(type(info.get(key)) is type(value) and info[key] == value, f"Incorrect {key}")


def verify(directory, commit, version, key, *, sealed):
    manifest = json.loads((directory / MANIFEST).read_bytes())
    require(manifest["sourceCommit"] == commit and manifest["version"] == version
            and manifest["publicKey"] == key and manifest["build"].isascii()
            and manifest["build"].isdigit() and int(manifest["build"]) > 0,
            "Candidate identity mismatch")
    names = filenames(version)
    expected = set(names) | {MANIFEST}
    if sealed:
        expected.update({SUMS, sparkle.FEED})
    require({p.name for p in directory.iterdir()} == expected
            and all(p.is_file() and not p.is_symlink() for p in directory.iterdir()),
            "Unexpected or missing candidate files")
    require(manifest["assets"] == {name: digest(directory / name) for name in expected - {MANIFEST, SUMS}},
            "Candidate checksum mismatch")
    archive = directory / names[0]
    with zipfile.ZipFile(archive) as bundle:
        verify_info(plistlib.loads(bundle.read("anyOne.app/Contents/Info.plist")), manifest)
    if sealed:
        require((directory / SUMS).read_text() == checksums(directory), "Checksum list mismatch")
        xml = ET.parse(directory / sparkle.FEED).getroot()
        enclosure = xml.find("channel/item/enclosure")
        require(enclosure is not None, "Missing update URL")
        signature = enclosure.get(sparkle.SP + "edSignature", "")
        require(len(base64.b64decode(signature, validate=True)) == 64, "Invalid update signature")
        expected_xml = ET.fromstring(sparkle.appcast(archive, manifest, signature))
        require(ET.tostring(xml) == ET.tostring(expected_xml), "Feed does not describe this candidate")
        sparkle.verify_signatures(archive, key, signature)
    return manifest


def checksums(directory):
    return "".join(f"{digest(file)}  {file.name}\n" for file in sorted(directory.iterdir())
                   if file.name != SUMS)


def license_files(commit):
    repo = f"https://github.com/{sparkle.REPO}"
    # Only development bundles may link to the current documentation.
    ref = commit or "main"
    guide = (ROOT / "docs/licensing.md").read_text(encoding="utf-8")
    guide = guide.replace("](../LICENSE)", "](anyOne-LICENSE)")
    guide = guide.replace("](../", f"]({repo}/blob/{ref}/")
    files = {"anyOne-LICENSE": (ROOT / "LICENSE").read_bytes(),
             "anyOne-LICENSING.md": guide.encode("utf-8")}
    for name in REQUIRED_NOTICES:
        source = ROOT / "docs/licenses" / name
        require(source.is_file() and not source.is_symlink() and source.stat().st_size > 0,
                f"Missing license notice: {name}")
        files[f"licenses/{name}"] = source.read_bytes()
    if commit is not None:
        require(re.fullmatch(r"[0-9a-f]{40}", commit), "Invalid source commit")
        files["anyOne-SOURCE.txt"] = (
            f"Corresponding source: {repo}/tree/{commit}\n"
            f"Source archive: {repo}/archive/{commit}.tar.gz\n"
            f"Build guide: {repo}/blob/{commit}/CONTRIBUTING.md\n"
        ).encode("utf-8")
    return files


def install_licenses(app, commit):
    resources = app / "Contents/Resources"
    (resources / "licenses").mkdir()
    for name, data in license_files(commit).items():
        (resources / name).write_bytes(data)


def verify_licenses(app, commit):
    require(commit, "Distribution requires an exact source commit")
    resources = app / "Contents/Resources"
    for name, expected in license_files(commit).items():
        packaged = resources / name
        require(packaged.is_file() and not packaged.is_symlink() and packaged.read_bytes() == expected,
                f"Missing or altered license notice: {name}")
    require((resources / "Sparkle-LICENSE").is_file()
            and (resources / "Sparkle-LICENSE").stat().st_size > 0, "Missing Sparkle license")


def smoke(archive, directory, manifest):
    subprocess.run(["ditto", "-x", "-k", archive, directory], check=True)
    app = directory / "anyOne.app"
    subprocess.run([ROOT / "scripts/verify-app.sh", app], check=True)
    binary = app / "Contents/MacOS/anyOne"
    linked = subprocess.check_output(["otool", "-L", binary], text=True)
    require("@rpath/Sparkle.framework/" in linked, "Missing Sparkle linkage")
    unexpected = set(sparkle.runpaths(binary)) - {
        "/usr/lib/swift", "@loader_path", "@executable_path/../Frameworks"}
    require(not unexpected, f"Unexpected framework search paths in distribution: {sorted(unexpected)}")
    verify_info(plistlib.loads((app / "Contents/Info.plist").read_bytes()), manifest)
    verify_licenses(app, manifest["sourceCommit"])
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="au.") as home:
        env = dict(HOME=home, ANYONE_HOME=home, ZDOTDIR=home, SHELL="/bin/zsh",
                   PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8")
        for attempt in (1, 2):
            sessions = subprocess.check_output([binary, "--sessions"], env=env, cwd=home, timeout=30)
            require(json.loads(sessions) == [], "Unexpected sessions in package smoke test")
            if HOSTED:
                report = Path(home) / f"launch-{attempt}.json"
                subprocess.run([binary, "--startup-report", report], env=env, cwd=home,
                               timeout=40, check=True)
                startup = json.loads(report.read_bytes())
                require(startup["selfcheck"] == dict(version=manifest["version"], vt_created=True,
                        vt_written=True, vt_readback_ok=True), "Packaged core self-check failed")
                if attempt == 2:
                    require(startup["cache_hit"], "Second launch failed to read the isolated cache")


def build(directory, version, number, key, *, testing=False):
    commit = git("rev-parse", "HEAD")
    if not testing:
        require(not git("status", "--porcelain"), "Build release assets from a clean checkout")
    zip_name, dmg_name = filenames(version)
    require(number.isascii() and number.isdigit() and int(number) > 0, "Invalid build number")
    sparkle.settings(key)
    directory.mkdir()
    (ROOT / "build").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "build") as temporary:
        work = Path(temporary)
        sparkle.extract(work)
        env = dict(os.environ, SPARKLE_SDK=str(work), SPARKLE_PUBLIC_ED_KEY=key,
                   RELEASE_VERSION=version, RELEASE_BUILD=number)
        subprocess.run([ROOT / "scripts/bundle-app.sh", "--distribution"], check=True, env=env)
        app = work / "anyOne.app"
        info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        if not testing:
            require(info["AnyOneSourceRevision"] == git("rev-parse", "--short=10", commit),
                    "Packaged revision mismatch")
        archive = directory / zip_name
        manifest = dict(version=version, build=number, sourceCommit=commit, publicKey=key,
                        minimumSystemVersion=info["LSMinimumSystemVersion"], architecture="arm64",
                        notes="测试更新 <&>" if testing else notes(version, commit))
        subprocess.run(["ditto", "-c", "-k", "--keepParent", app, archive], check=True)
        # The installer image comes from the tested ZIP, not a second build.
        image = work / "image"
        smoke(archive, image, manifest)
        shutil.copyfile(ROOT / "LICENSE", image / "LICENSE")
        (image / "Applications").symlink_to("/Applications")
        dmg = directory / dmg_name
        subprocess.run(["hdiutil", "create", "-quiet", "-volname", "anyOne", "-format", "UDZO",
                        "-srcfolder", image, dmg], check=True)
        subprocess.run(["hdiutil", "verify", "-quiet", dmg], check=True)
        manifest["assets"] = {name: digest(directory / name) for name in (zip_name, dmg_name)}
        (directory / MANIFEST).write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n")
        verify(directory, commit, version, key, sealed=False)


def seal(directory, commit, version, key, seed):
    manifest = verify(directory, commit, version, key, sealed=False)
    archive = directory / filenames(version)[0]
    with tempfile.TemporaryDirectory() as sdk:
        sparkle.extract(Path(sdk))
        sparkle.sign(Path(sdk), seed, archive, manifest)
    manifest["assets"][sparkle.FEED] = digest(directory / sparkle.FEED)
    (directory / MANIFEST).write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n")
    (directory / SUMS).write_text(checksums(directory))
    verify(directory, commit, version, key, sealed=True)
    print(f"Verified anyOne {version} ({manifest['build']}) · {digest(directory / MANIFEST)}")


def test():
    seed = base64.b64encode(secrets.token_bytes(32)).decode()
    key = sparkle.public_key(seed)
    with tempfile.TemporaryDirectory() as work:
        directory = Path(work) / "dist"
        build(directory, "0.0.2", "2", key, testing=True)
        commit = git("rev-parse", "HEAD")
        seal(directory, commit, "0.0.2", key, seed)
        feed = directory / sparkle.FEED
        archive = directory / filenames("0.0.2")[0]
        signature = ET.parse(feed).find("channel/item/enclosure").get(sparkle.SP + "edSignature")
        sdk = Path(work) / "tools"
        sdk.mkdir()
        sparkle.extract(sdk)
        other = base64.b64encode(secrets.token_bytes(32)).decode()
        for path, args in ((feed, ()), (archive, (signature,))):
            original = path.read_bytes()
            expect_rejection(sdk, other, path, *args)
            # A trailing byte after Sparkle's XML signature comment is outside
            # the signed body. Change the actual version without changing length.
            if path == feed:
                path.write_bytes(path.read_bytes().replace(b"0.0.2", b"0.0.3"))
            else:
                with path.open("ab") as stream:
                    stream.write(b"changed")
            expect_rejection(sdk, seed, path, *args)
            try:
                sparkle.verify_signatures(archive, key, signature)
            except ValueError:
                pass
            else:
                raise ValueError(f"Public-key verification accepted a modified {path.name}")
            path.write_bytes(original)
        summary = dict(sourceCommit=commit, arch=platform.machine(), macOS=platform.mac_ver()[0],
                       manifestSHA256=digest(directory / MANIFEST), signingKey="disposable",
                       verified=["bundle", "runpaths", "zip", "dmg", "appcast", "wrongKey", "tamper"],
                       sessionQueries=2, startupReports=2 if HOSTED else 0)
        report = ROOT / "build/check/report.json"
        report.parent.mkdir(exist_ok=True)
        report.write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps(summary))


def expect_rejection(sdk, seed, path, *args):
    try:
        sparkle.sign_tool(sdk, seed, "--verify", path, *args)
    except ValueError:
        return
    raise ValueError(f"Sparkle accepted an invalid signature for {path.name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["notices", "configure", "test", "build", "seal"])
    parser.add_argument("app", type=Path, nargs="?")
    args = parser.parse_args()
    os.chdir(ROOT)
    if args.action == "notices":
        install_licenses(args.app, None)
    elif args.action == "configure":
        install_licenses(args.app, git("rev-parse", "--verify", "HEAD"))
        sparkle.configure(args.app)
    elif args.action == "test":
        test()
    else:
        seed = os.environ.pop("SPARKLE_PRIVATE_ED_KEY", "").strip()
        key = os.environ["SPARKLE_PUBLIC_ED_KEY"]
        version = os.environ["RELEASE_VERSION"]
        if args.action == "build":
            build(DIST, version, os.environ["RELEASE_BUILD"], key)
        else:
            seal(DIST, git("rev-parse", "HEAD"), version, key, seed)
