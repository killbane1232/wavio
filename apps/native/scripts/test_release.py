"""Exercise the release contract with an ephemeral identity and no network."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

import release


class ReleaseTests(unittest.TestCase):
    def test_explicit_release_commit(self):
        self.assertEqual(release.branch_tag("Release Rustio v1.6.1"), "v1.6.1")
        for title in ("Fix Rustio v1.6.1", "Release Rustio v1.6.1 test", "Release Rustio v1.06.1",
                      "Release Rustio v1.6.1-rc", "Release Rustio v1.6.1\nfoo=bar"):
            with self.assertRaises(ValueError):
                release.branch_tag(title)

    def test_android_code(self):
        self.assertEqual(release.version_code("v1.6.1"), 1_006_001)
        self.assertEqual(release.version_code("2099.999.999"), 2_099_999_999)
        for tag in ["v0.0.0", "v01.0.0", "1.0.0-rc", "vv1.0.0", "1.2", "1.0.0\n",
                    "2100.0.0", "1.1000.0", "1.0.1000", "1.2.3/extra", "1.2.3+build"]:
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.version_code(tag)

    def test_no_downgrades_or_duplicate_versions(self):
        release.check_order("v1.10.0", ["unrelated", "v1.9.999"])
        for tag in ("v1.9.9", "1.10.0"):
            with self.assertRaises(ValueError):
                release.check_order(tag, ["v1.10.0"])

    def test_missing_package(self):
        with tempfile.TemporaryDirectory() as temp, self.assertRaises(ValueError):
            release.sign(Path(temp), "v1.2.3", "example/test", b"")

    def test_android_release(self):
        self.check_signed_release(["android.apk"])

    def test_signed_manifest_and_upload(self):
        self.check_signed_release(["android.apk", "macos-arm64.zip"])

    def check_signed_release(self, suffixes):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            out = path / "dist"
            out.mkdir()
            for suffix in suffixes:
                (out / f"Rustio-1.2.3-{suffix}").write_bytes(suffix.encode())
            key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"])
            public = path / "public.der"
            subprocess.run(["openssl", "pkey", "-pubout", "-outform", "DER", "-out", public],
                           input=key, check=True)
            tag = "v1.2.3"
            release.sign(out, tag, "example/test", key, public)
            manifest = out / release.MANIFEST
            data = json.loads(manifest.read_bytes())
            self.assertEqual(data["tag"], tag)
            self.assertEqual(data["version"], "1.2.3")
            self.assertEqual(data["repository"], "example/test")
            self.assertEqual(data["assets"], [release.asset(f) for f in sorted(out.glob("Rustio-*"))])
            files = [{"state": "uploaded", "name": f.name, "digest": "sha256:" + release.sha256(f),
                      "size": f.stat().st_size} for f in out.iterdir()]
            draft = {"tag_name": tag, "draft": True, "prerelease": False, "assets": files}
            release.verify_upload(out, tag, draft)
            for change in ({"draft": False}, {"tag_name": "v1.2.2"}, {"assets": files[:-1]}):
                with self.assertRaises(ValueError):
                    release.verify_upload(out, tag, {**draft, **change})
            files[0]["digest"] = "sha256:" + "0" * 64
            with self.assertRaises(ValueError):
                release.verify_upload(out, tag, draft)
            manifest.write_bytes(manifest.read_bytes() + b" ")
            failed = subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                                     "-keyform", "DER", "-inkey", public, "-in", manifest,
                                     "-sigfile", out / (release.MANIFEST + ".sig")], capture_output=True)
            self.assertNotEqual(failed.returncode, 0)
