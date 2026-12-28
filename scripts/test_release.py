"""Offline release contract tests. No GitHub writes or access to a signing account."""
import base64
import json
import os
from pathlib import Path
import plistlib
import re
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET
import zipfile

import github_release as remote
import release
import sparkle


KEY = base64.b64encode(bytes(range(32))).decode()
SHA = "a" * 40


class ReleaseTests(unittest.TestCase):
    def test_local_doc_links_and_images_exist(self):
        for name in ("README.md", "README.zh.md", "CONTRIBUTING.md", "docs/releasing.md", "docs/licensing.md"):
            doc = release.ROOT / name
            for link in re.findall(r"\]\(([^)]+)\)", doc.read_text()):
                path = link.split("#")[0]
                if path and "://" not in path:
                    self.assertTrue((doc.parent / path).exists(), f"{name}: {link}")

    def test_rust_notices_match_lockfile(self):
        notices = release.ROOT / "docs/licenses/rust-dependencies.txt"
        self.assertEqual(notices.read_text().splitlines()[0],
                         f"Cargo.lock SHA256: {release.digest(release.ROOT / 'Cargo.lock')}")

    def test_missing_required_notice_in_source_stops_packaging(self):
        source = release.ROOT / "docs/licenses"
        self.assertEqual(set(release.REQUIRED_NOTICES), {p.name for p in source.glob("*.txt")})
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "docs/licenses").mkdir(parents=True)
            for path in ("LICENSE", "docs/licensing.md"):
                (root / path).write_bytes((release.ROOT / path).read_bytes())
            for path in source.glob("*.txt"):
                if path.name != "highway-BSD3.txt":
                    (root / "docs/licenses" / path.name).write_bytes(path.read_bytes())
            with patch.object(release, "ROOT", root), self.assertRaisesRegex(ValueError, "highway-BSD3"):
                release.license_files(SHA)

    def test_distribution_license_notices_and_source_link(self):
        with tempfile.TemporaryDirectory() as temporary:
            app = Path(temporary) / "anyOne.app"
            resources = app / "Contents/Resources"
            resources.mkdir(parents=True)
            release.install_licenses(app, SHA)
            (resources / "Sparkle-LICENSE").write_text("fixture")
            release.verify_licenses(app, SHA)
            repo = "https://github.com/JS-banana/anyOne"
            notice = (resources / "anyOne-SOURCE.txt").read_text()
            self.assertIn(f"{repo}/archive/{SHA}.tar.gz", notice)
            self.assertIn(f"{repo}/tree/{SHA}", notice)
            self.assertIn(f"{repo}/blob/{SHA}/CONTRIBUTING.md", notice)
            guide = (resources / "anyOne-LICENSING.md").read_text()
            links = re.findall(r"\]\(([^)]+)\)", guide)
            self.assertIn("anyOne-LICENSE", links)
            for name in ("Cargo.lock", "CONTRIBUTING.md"):
                self.assertIn(f"{repo}/blob/{SHA}/{name}", links)
            for link in links:
                if "://" not in link:
                    self.assertTrue((resources / link).is_file(), link)
            for name in release.REQUIRED_NOTICES:
                self.assertEqual((resources / "licenses" / name).read_bytes(),
                                 (release.ROOT / "docs/licenses" / name).read_bytes())
            for name in ("anyOne-LICENSE", "anyOne-LICENSING.md", "licenses/highway-BSD3.txt",
                         "licenses/ghostty-vt-MIT.txt", "anyOne-SOURCE.txt"):
                target = resources / name
                original = target.read_bytes()
                target.unlink()
                with self.assertRaises(ValueError):
                    release.verify_licenses(app, SHA)
                target.write_text("wrong")
                with self.assertRaises(ValueError):
                    release.verify_licenses(app, SHA)
                target.write_bytes(original)

    def test_changelog_and_patch_order(self):
        release.changes((release.ROOT / "CHANGELOG.md").read_text())
        for text in ["## 1.2.3\n", "## 01.2.3\nx", "## 1.0.0\nx\n## 2.0.0\ny",
                     "## 1.0.0\nx\n## 1.0.0\ny"]:
            with self.subTest(text=text), self.assertRaises(ValueError):
                release.changes(text)
        self.assertEqual(remote.next_version("0.1.0", []), "0.1.0")
        self.assertEqual(remote.next_version("0.1.0", ["0.1.9", "0.1.10"]), "0.1.11")
        self.assertEqual(remote.next_version("1.0.0", ["0.1.9"]), "1.0.0")
        with self.assertRaises(ValueError):
            release.filenames("../bad")

    def test_rerun_preserves_draft_and_superseded_head_is_skipped(self):
        with patch.object(remote, "api") as api, patch.object(remote, "git") as git, \
                patch.object(remote, "releases") as find, patch.object(remote, "validate_assets") as verify, \
                patch.object(remote, "report"):
            api.return_value = {"object": {"sha": "b" * 40}}
            remote.plan(SHA)
            git.assert_not_called()
            api.return_value = {"object": {"sha": SHA}}
            git.return_value = ""
            draft = dict(draft=True, html_url="existing", target_commitish=SHA,
                         tag_name="untagged-012abc", name="anyOne v0.1.0")
            find.return_value = [draft]
            remote.plan(SHA)
            verify.assert_called_once_with(draft, "0.1.0", SHA)

    def test_staged_app_drops_toolchain_runpaths_before_signing(self):
        local = "@executable_path/../Frameworks"
        xcode = "/Applications/Xcode 27.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift"
        metal = "/var/run/com.apple.security.cryptexd/mnt/Metal.xctoolchain/usr/lib/swift-6.2/macosx"
        paths = ["/usr/lib/swift", "@loader_path", metal, xcode, local]
        listing = "".join(f"      cmd LC_RPATH\n  cmdsize 128\n     path {p} (offset 12)\n" for p in paths)
        with tempfile.TemporaryDirectory() as temporary, patch.object(sparkle.subprocess, "check_output") as read, \
                patch.object(sparkle.subprocess, "run") as edit, \
                patch.dict(os.environ, SPARKLE_PUBLIC_ED_KEY=KEY, RELEASE_VERSION="1.0.0", RELEASE_BUILD="1"):
            app = Path(temporary) / "anyOne.app"
            binary = app / "Contents/MacOS/anyOne"
            (app / "Contents").mkdir(parents=True)
            (app / "Contents/Info.plist").write_bytes(plistlib.dumps({}))
            read.return_value = listing
            sparkle.configure(app)
            edit.assert_called_once_with(["xcrun", "install_name_tool", "-delete_rpath", metal,
                                          "-delete_rpath", xcode, binary], check=True)
            read.return_value = listing.replace(metal, "@loader_path").replace(xcode, "/usr/lib/swift")
            sparkle.configure(app)
            for invalid in (listing.replace(local, "@loader_path"), listing + "      cmd LC_RPATH\n"):
                read.return_value = invalid
                with self.assertRaisesRegex(ValueError, "search path"):
                    sparkle.configure(app)
            self.assertEqual(edit.call_count, 1)

    def test_signed_settings_are_mandatory(self):
        manifest = dict(version="1.2.3", build="4", publicKey=KEY, minimumSystemVersion="14.0")
        info = dict(sparkle.settings(KEY), CFBundleIdentifier=sparkle.BUNDLE,
                    CFBundleExecutable="anyOne", CFBundleShortVersionString="1.2.3",
                    CFBundleVersion="4", LSMinimumSystemVersion="14.0")
        release.verify_info(info, manifest)
        for name in info:
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, name):
                release.verify_info({**info, name: None}, manifest)
        for malformed in ["", "A" * 44, "not a key"]:
            with self.assertRaises(ValueError):
                sparkle.settings(malformed)

    def test_signed_notes_are_bound_to_the_download(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            archive, dmg = (directory / name for name in release.filenames("1.0.2"))
            info = dict(sparkle.settings(KEY), CFBundleIdentifier=sparkle.BUNDLE,
                        CFBundleExecutable="anyOne", CFBundleShortVersionString="1.0.2",
                        CFBundleVersion="42", LSMinimumSystemVersion="14.0")
            with zipfile.ZipFile(archive, "w") as bundle:
                bundle.writestr("anyOne.app/Contents/Info.plist", plistlib.dumps(info))
            dmg.write_bytes(b"sample")
            manifest = dict(sourceCommit=SHA, version="1.0.2", build="42", publicKey=KEY,
                            minimumSystemVersion="14.0", notes="会话 & <script>")
            feed = directory / sparkle.FEED
            feed.write_bytes(sparkle.appcast(archive, manifest, base64.b64encode(bytes(64)).decode()))
            item = ET.parse(feed).find("channel/item")
            self.assertEqual(item.find("description").get(sparkle.SP + "format"), "plain-text")
            self.assertEqual(item.findtext("description"), manifest["notes"])
            self.assertEqual(item.find("enclosure").get("url"),
                             f"{sparkle.RELEASES}/download/v1.0.2/{archive.name}")
            manifest["assets"] = {p.name: sparkle.digest(p) for p in (archive, dmg, feed)}
            (directory / release.MANIFEST).write_text(json.dumps(manifest))
            (directory / release.SUMS).write_text(release.checksums(directory))

            def verify():
                return release.verify(directory, SHA, "1.0.2", KEY, sealed=True)

            # Matching checksums and a correctly sized signature are insufficient.
            with self.assertRaisesRegex(ValueError, "Invalid Sparkle"):
                verify()
            with patch.object(sparkle, "verify_signatures") as check:
                self.assertEqual(verify(), manifest)
                check.assert_called_once_with(archive, KEY, base64.b64encode(bytes(64)).decode())
            for path in (archive, dmg, feed, directory / release.SUMS):
                original = path.read_bytes()
                path.write_bytes(original + b"x")
                with self.subTest(name=path.name), self.assertRaisesRegex(ValueError, "[Cc]hecksum"):
                    verify()
                path.write_bytes(original)

    def test_plan_reserves_versions_from_private_drafts_and_public_tags(self):
        items = [dict(tag_name="untagged-99", name="anyOne v0.1.2", draft=True, target_commitish="b" * 40)]
        with tempfile.TemporaryDirectory() as work, patch.object(remote, "git") as git, \
                patch.object(remote, "api", return_value={"object": {"sha": SHA}}) as api, \
                patch.object(remote, "releases", return_value=items), patch.object(remote, "report") as report:
            git.side_effect = ["", "v0.1.1", "## 0.1.0\n- Notes", "42"]
            output = Path(work) / "output"
            with patch.dict(os.environ, GITHUB_OUTPUT=str(output)):
                remote.plan(SHA)
            self.assertEqual(output.read_text(), "version=0.1.3\nbuild=42\n")
            self.assertIn("no CHANGELOG entry", report.call_args.args[0])
            api.assert_called_once_with("git/ref/heads/main")

    def test_candidate_upload_uses_only_the_draft_id_without_creating_a_tag(self):
        draft = dict(draft=True, target_commitish=SHA, tag_name="v1.0.2", id=11)
        manifest = dict(notes="changes", minimumSystemVersion="14.0", build="42")
        with tempfile.TemporaryDirectory() as work, patch.object(remote, "DIST", Path(work)), \
                patch.object(remote, "verify", return_value=manifest), patch.object(remote, "receipt"), \
                patch.object(remote, "notes", return_value="changes"), patch.object(remote, "api") as api, \
                patch.object(remote, "releases", return_value=[]), patch.object(remote, "check_assets"), \
                patch.object(remote.subprocess, "run") as upload, patch.dict(os.environ, SPARKLE_PUBLIC_ED_KEY=KEY):
            (Path(work) / "sample.zip").touch()
            api.side_effect = [dict(object=dict(sha=SHA)), [], draft, draft, []]
            remote.draft(SHA, "1.0.2")
            self.assertEqual([call.args for call in api.call_args_list if len(call.args) > 1],
                             [("releases", "POST")])
            payload = api.call_args_list[2].kwargs
            self.assertTrue(payload["draft"])
            self.assertEqual(payload["target_commitish"], SHA)
            self.assertIn("/releases/11/assets?name=sample.zip", upload.call_args.args[0][2])

    def test_publish_rejects_changed_remote_or_lower_version(self):
        tag = "v1.0.2"
        draft = dict(id=20, tag_name=tag, draft=True, target_commitish=SHA, assets=[
            dict(id=1, name="manifest", state="uploaded", digest="original", download_count=0)])
        with patch.object(remote, "releases") as releases, patch.object(remote, "git", return_value="42"), \
                patch.object(remote, "report") as report, \
                patch.object(remote, "validate_assets", return_value=42), patch.object(remote, "api") as api:
            releases.return_value = [draft, dict(draft=False, prerelease=False, tag_name="v1.0.3")]
            with self.assertRaisesRegex(ValueError, "roll back"):
                remote.publish("1.0.2", "0" * 64, confirm=True)
            releases.return_value = [draft, dict(draft=False, prerelease=False, tag_name="v1.0.1")]
            with self.assertRaisesRegex(ValueError, "higher build"):
                remote.publish("1.0.2", "0" * 64, confirm=True)
            api.assert_not_called()
            releases.return_value = [draft]
            api.return_value = dict(draft, assets=[dict(draft["assets"][0], id=2)])
            with self.assertRaisesRegex(ValueError, "changed"):
                remote.publish("1.0.2", "0" * 64, confirm=True)
            public = dict(draft, prerelease=False, draft=False, immutable=True)
            api.side_effect = [dict(draft, assets=[dict(draft["assets"][0], download_count=1)]),
                               [], {}, public, {"sha": SHA}]
            remote.publish("1.0.2", "0" * 64, confirm=True)
            api.assert_any_call("releases/20", "PATCH", tag_name=tag, target_commitish=SHA,
                                draft=False, prerelease=False, make_latest="true")
            self.assertIn("immutable release", report.call_args.args[0])
            api.side_effect = [draft, [], {}, dict(public, immutable=False), {"sha": SHA}]
            remote.publish("1.0.2", "0" * 64, confirm=True)
            self.assertIn("::warning::", report.call_args.args[0])
            api.side_effect = [draft, [], {}, dict(public, assets=[])]
            with self.assertRaisesRegex(ValueError, "Published release mismatch"):
                remote.publish("1.0.2", "0" * 64, confirm=True)

    def test_dry_run_and_latest_recheck_never_publish(self):
        draft = dict(id=23, tag_name="v1.0.2", draft=True, prerelease=True,
                     target_commitish=SHA, assets=[])
        latest = dict(draft, draft=False, prerelease=False, immutable=True)
        with patch.object(remote, "releases") as releases, patch.object(remote, "git", return_value="42"), \
                patch.object(remote, "validate_assets", return_value=42) as validate, patch.object(remote, "report"), \
                patch.object(remote, "api") as api:
            releases.return_value = [draft]
            api.side_effect = [draft, []]
            remote.publish("1.0.2", "0" * 64, confirm=False)
            validate.assert_called_once_with(draft, "1.0.2", SHA, "0" * 64)
            releases.return_value = [latest]
            for confirm in (True, False):
                api.side_effect = [latest, {"sha": SHA}]
                remote.publish("1.0.2", "0" * 64, confirm=confirm)
                validate.assert_called_with(latest, "1.0.2", SHA, "0" * 64)
            self.assertTrue(all(len(call.args) == 1 for call in api.call_args_list))

    def test_public_download_checks_client_urls_and_retries_stale_feed_without_credentials(self):
        with tempfile.TemporaryDirectory() as work, patch.object(remote.time, "sleep"), \
                patch.object(remote.subprocess, "run") as curl:
            path = Path(work) / sparkle.FEED
            path.write_bytes(b"accepted")
            asset = dict(digest="sha256:" + sparkle.digest(path))

            def fetch(args, *, env):
                self.assertEqual(set(env), {"PATH"})
                self.assertEqual(args[-1],
                                 "https://github.com/JS-banana/anyOne/releases/latest/download/appcast.xml")
                path.write_bytes(b"stale" if curl.call_count == 1 else b"accepted")
                return remote.subprocess.CompletedProcess(args, 0)

            curl.side_effect = fetch
            remote.download_public(asset, "1.0.2", path)
            self.assertEqual(curl.call_count, 2)
            curl.side_effect = None
            curl.return_value.returncode = 22
            name = release.filenames("1.0.2")[0]
            with self.assertRaisesRegex(ValueError, "unavailable or stale"):
                remote.download_public(asset, "1.0.2", Path(work) / name)
            self.assertEqual(curl.call_args.args[0][-1], f"{sparkle.RELEASES}/download/v1.0.2/{name}")

    def test_publish_needs_the_tested_digest_and_unused_tag(self):
        names = [*release.filenames("1.0.0"), sparkle.FEED, release.SUMS, release.MANIFEST]
        draft = dict(id=1, tag_name="v1.0.0", draft=True, target_commitish=SHA,
                     assets=[dict(name=name, id=i) for i, name in enumerate(names)])
        with patch.object(remote, "api") as api, patch.object(remote.subprocess, "run") as download:
            api.return_value = [dict(ref="refs/tags/v1.0.0")]
            with self.assertRaisesRegex(ValueError, "existing tag"):
                remote.validate_assets(draft, "1.0.0", SHA, "a" * 64)
            download.assert_not_called()
            api.return_value = []
            with self.assertRaisesRegex(ValueError, "Unaccepted"):
                remote.validate_assets(draft, "1.0.0", SHA, "a" * 64)


if __name__ == "__main__":
    unittest.main()
