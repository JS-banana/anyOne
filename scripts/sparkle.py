"""Pinned macOS updater, distribution settings and Ed25519 appcast."""
import base64
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
VERSION = "2.11.0"
SHA256 = "34940e60a4f8a0b1c3bcbb8a6ecc15a0708b55d0b667e9a3bfc732df354bb89e"
BUNDLE = "dev.anyone.app"
REPO = "JS-banana/anyOne"
RELEASES = f"https://github.com/{REPO}/releases"
FEED = "appcast.xml"
FEED_URL = f"{RELEASES}/latest/download/{FEED}"
NS = "http://www.andymatuschak.org/xml-namespaces/sparkle"
ET.register_namespace("sparkle", NS)
SP = "{" + NS + "}"


def digest(path):
    with path.open("rb") as stream:
        sha = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(block)
    return sha.hexdigest()


def extract(directory):
    """Cache only the archive. Always verify before extracting executable tools."""
    cache = Path(os.environ.get("ANYONE_DEPS_DIR", Path.home() / "Library/Caches/anyone-deps"))
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / f"Sparkle-{VERSION}.tar.xz"
    if not archive.is_file() or digest(archive) != SHA256:
        with tempfile.TemporaryDirectory(dir=cache) as temporary:
            download = Path(temporary) / archive.name
            url = f"https://github.com/sparkle-project/Sparkle/releases/download/{VERSION}/{archive.name}"
            subprocess.run(["curl", "-q", "-fsSL", "--retry", "3", "--proto", "=https",
                            "--proto-redir", "=https", "-o", download, url], check=True)
            if digest(download) != SHA256:
                raise ValueError("Sparkle archive checksum mismatch")
            download.replace(archive)
    subprocess.run(["tar", "-xf", archive, "-C", directory, "./LICENSE", "./Sparkle.framework",
                    "./bin"], check=True)


def settings(key):
    raw = base64.b64decode(key, validate=True)
    if len(raw) != 32 or base64.b64encode(raw).decode() != key:
        raise ValueError("Expected an Ed25519 public key")
    return dict(SUPublicEDKey=key, SUFeedURL=FEED_URL,
                SUEnableAutomaticChecks=False, SUAllowsAutomaticUpdates=False,
                SURequireSignedFeed=True, SURequireFeedBundleIdentifier=True,
                SUVerifyUpdateBeforeExtraction=True, SUSignedFeedFailureExpirationInterval=0,
                SUAllowsPackageUpdates=False)


def runpaths(binary):
    commands = subprocess.check_output(["otool", "-l", binary], text=True)
    paths = re.findall(r"^\s*cmd LC_RPATH\n\s*cmdsize \d+\n\s*path (.+) \(offset \d+\)$",
                       commands, re.MULTILINE)
    if len(paths) != commands.count("cmd LC_RPATH") or "@executable_path/../Frameworks" not in paths:
        raise ValueError("Cannot verify the bundled Sparkle search path")
    return paths


def configure(app):
    # SwiftPM adds the build machine's Xcode and Metal toolchains ahead of the
    # bundled framework. Edit only the staged executable, before codesigning it.
    binary = app / "Contents/MacOS/anyOne"
    toolchains = [p for p in runpaths(binary) if p.startswith("/") and ".xctoolchain/" in p]
    if toolchains:
        options = [arg for p in toolchains for arg in ("-delete_rpath", p)]
        subprocess.run(["xcrun", "install_name_tool", *options, binary], check=True)

    path = app / "Contents/Info.plist"
    info = plistlib.loads(path.read_bytes())
    info.update(settings(os.environ["SPARKLE_PUBLIC_ED_KEY"]))
    info.update(CFBundleShortVersionString=os.environ["RELEASE_VERSION"],
                CFBundleVersion=os.environ["RELEASE_BUILD"])
    path.write_bytes(plistlib.dumps(info))


def public_key(seed):
    # Sparkle's modern key format is a base64-encoded 32-byte private seed.
    program = """
import CryptoKit
import Foundation
guard let line = readLine(), let seed = Data(base64Encoded: line),
    let key = try? Curve25519.Signing.PrivateKey(rawRepresentation: seed) else { exit(1) }
print(key.publicKey.rawRepresentation.base64EncodedString())
"""
    result = subprocess.run(["xcrun", "swift", "-e", program], input=seed, text=True,
                            capture_output=True)
    if result.returncode:
        raise ValueError("Invalid Sparkle signing seed")
    return result.stdout.strip()


def sign_tool(sdk, seed, *arguments):
    # Never allow a key, a malformed-key diagnostic or a token onto argv or into CI logs.
    if not seed:
        raise ValueError("Missing Sparkle signing key")
    result = subprocess.run([sdk / "bin/sign_update", "--ed-key-file", "-", *arguments],
                            input=seed + "\n", text=True, capture_output=True,
                            env={k: os.environ[k] for k in ("PATH", "HOME", "TMPDIR") if k in os.environ})
    if result.returncode:
        raise ValueError("Sparkle signing or verification failed")
    return result.stdout.strip()


def appcast(archive, manifest, signature):
    version = manifest["version"]
    rss = ET.Element("rss", version="2.0")
    channel = ET.SubElement(rss, "channel")
    ET.SubElement(channel, "title").text = "anyOne"
    ET.SubElement(channel, SP + "bundleIdentifier").text = BUNDLE
    item = ET.SubElement(channel, "item")
    ET.SubElement(item, "title").text = f"anyOne {version}"
    ET.SubElement(item, SP + "version").text = manifest["build"]
    ET.SubElement(item, SP + "shortVersionString").text = version
    ET.SubElement(item, SP + "minimumSystemVersion").text = manifest["minimumSystemVersion"]
    ET.SubElement(item, "link").text = f"{RELEASES}/tag/v{version}"
    ET.SubElement(item, "description", {SP + "format": "plain-text"}).text = manifest["notes"]
    ET.SubElement(item, "enclosure", {
        "url": f"{RELEASES}/download/v{version}/{archive.name}",
        "length": str(archive.stat().st_size), "type": "application/octet-stream",
        SP + "edSignature": signature,
    })
    return ET.tostring(rss, encoding="utf-8", xml_declaration=True)


def sign(sdk, seed, archive, manifest):
    if public_key(seed) != manifest["publicKey"]:
        raise ValueError("Signing key does not match this candidate")
    signature = sign_tool(sdk, seed, "-p", archive)
    sign_tool(sdk, seed, "--verify", archive, signature)
    feed = archive.parent / FEED
    feed.write_bytes(appcast(archive, manifest, signature))
    sign_tool(sdk, seed, feed)
    sign_tool(sdk, seed, "--verify", feed)


def verify_signatures(archive, key, signature):
    result = subprocess.run([shutil.which("node") or "bun", ROOT / "scripts/verify-update.mjs",
                             archive.parent / FEED, archive],
                            input=json.dumps([key, signature]), text=True, capture_output=True,
                            env={"PATH": os.environ["PATH"]})
    if result.returncode:
        raise ValueError("Invalid Sparkle feed or archive signature: " + result.stderr.strip())
