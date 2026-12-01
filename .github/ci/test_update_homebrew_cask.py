import base64
import hashlib
import io
import runpy
import unittest
from argparse import Namespace
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import Mock, call, patch
from urllib.error import HTTPError

from platforms import select


SCRIPT = Path(__file__).with_name("update-homebrew-cask.py")
RECONCILE = runpy.run_path(str(SCRIPT))["reconcile"]
TAG = "rust-release-900-10"
COMMIT = "a" * 40
BLOB = "b" * 40
DMG = b"fixture signed DMG"
DIGEST = hashlib.sha256(DMG).hexdigest()
CURRENT_CASK = (SCRIPT.parents[2] / "Casks/drill.rb").read_text()


def file(path, data):
    return {"type": "file", "encoding": "base64", "path": path, "sha": BLOB,
            "content": base64.encodebytes(data.encode()).decode()}


class CaskRelease(unittest.TestCase):
    def setUp(self):
        self.tag_ref = {"object": {"type": "commit", "sha": COMMIT}}
        self.asset = {
            "name": "Drill-macos-arm64.dmg",
            "state": "uploaded",
            "browser_download_url": f"https://github.com/yatima1460/Drill/releases/download/{TAG}/Drill-macos-arm64.dmg",
            "digest": f"sha256:{DIGEST}",
        }
        self.release = {
            "tag_name": TAG,
            "target_commitish": COMMIT,
            "draft": False,
            "prerelease": False,
            "published_at": "2026-12-01T10:00:00Z",
            "body": f"Signed Drill-macos-arm64.dmg SHA-256: {DIGEST}\n\n## What's Changed\n",
            "assets": [self.asset],
        }
        lines = CURRENT_CASK.splitlines(keepends=True)
        lines[1:3] = ['  version "2.1.0,900-9"\n', f'  sha256 "{"0" * 64}"\n']
        self.cask = "".join(lines)
        self.fixtures = {
            "releases/latest": self.release,
            f"git/ref/tags/{TAG}": self.tag_ref,
            f"contents/Cargo.toml?ref={COMMIT}": file("Cargo.toml", '[package]\nversion = "2.1.0"\n'),
        }
        self.api = Mock(side_effect=self.github_api)
        self.download = Mock(side_effect=lambda *unused, **kwargs: io.BytesIO(DMG))

    def github_api(self, path, payload=None):
        if path == "contents/Casks/drill.rb?ref=main":
            return file("Casks/drill.rb", self.cask)
        if path == "contents/Casks/drill.rb" and payload is not None:
            return {"commit": {"html_url": "https://github.com/yatima1460/Drill/commit/fixture"}}
        return self.fixtures[path]

    def reconcile(self, **overrides):
        args = Namespace(**{"tag": TAG, "commit": COMMIT, "signed_sha256": DIGEST,
                            "dry_run": False, **overrides})
        with (
            patch.dict(RECONCILE.__globals__, {"github_api": self.api, "urlopen": self.download}),
            redirect_stdout(io.StringIO()) as output,
        ):
            RECONCILE(args)
        return output.getvalue()

    def test_update_changes_only_version_and_digest_with_blob_precondition(self):
        self.assertIn("Updated Casks/drill.rb to 2.1.0,900-10", self.reconcile())
        self.assertEqual(self.api.call_args_list[:-1], [
            call("releases/latest"), call(f"git/ref/tags/{TAG}"),
            call(f"contents/Cargo.toml?ref={COMMIT}"), call("contents/Casks/drill.rb?ref=main"),
        ])
        path, put = self.api.call_args.args
        self.assertEqual(path, "contents/Casks/drill.rb")
        self.assertEqual(put["branch"], "main")
        self.assertEqual(put["sha"], BLOB)
        candidate = base64.b64decode(put["content"]).decode()
        self.assertEqual(candidate.splitlines()[1:3],
                         ['  version "2.1.0,900-10"', f'  sha256 "{DIGEST}"'])
        self.assertEqual(candidate.splitlines()[3:], self.cask.splitlines()[3:])
        self.download.assert_called_once_with(self.asset["browser_download_url"], timeout=30)
        self.cask = candidate
        self.assertIn("already points to", self.reconcile())
        self.assertEqual(self.api.call_args, call("contents/Casks/drill.rb?ref=main"))
        self.assertEqual(select(["Casks/drill.rb"], "push"), (set(), False))

    def test_dry_run_and_recovery_use_the_original_signing_note(self):
        self.assertIn("Would update Casks/drill.rb", self.reconcile(signed_sha256=None, dry_run=True))
        self.assertEqual(self.api.call_args, call("contents/Casks/drill.rb?ref=main"))
        self.assertIn("Updated Casks/drill.rb", self.reconcile(signed_sha256=None))
        line = self.release["body"].splitlines()[0]
        for body in ("", "Generated notes\n" + line, line + "\n" + line, line + " bad"):
            with self.subTest(body=body):
                self.release["body"] = body
                with self.assertRaisesRegex(ValueError, "single signing digest"):
                    self.reconcile(signed_sha256=None)
                self.assertEqual(self.api.call_args, call(f"git/ref/tags/{TAG}"))

    def test_newer_canonical_release_skips_stale_update(self):
        newer = "rust-release-901-1"
        self.release["tag_name"] = newer
        self.fixtures[f"compare/{COMMIT}...{newer}"] = {"status": "ahead"}
        self.assertIn(f"{newer} is the newer production release", self.reconcile())
        self.assertEqual(self.api.call_args, call(f"compare/{COMMIT}...{newer}"))
        self.download.assert_not_called()
        self.fixtures[f"compare/{COMMIT}...{newer}"] = {"status": "behind"}
        with self.assertRaisesRegex(ValueError, "is not GitHub's latest release"):
            self.reconcile()

    def test_unstable_release_or_wrong_commit_never_reads_the_cask(self):
        self.release["prerelease"] = True
        with self.assertRaisesRegex(ValueError, "published and stable"):
            self.reconcile()
        self.release["prerelease"] = False
        for obj in ({"type": "tag", "sha": COMMIT}, {"type": "commit", "sha": BLOB}):
            self.tag_ref["object"] = obj
            with self.assertRaisesRegex(ValueError, "expected release commit"):
                self.reconcile()
        self.tag_ref["object"] = {"type": "commit", "sha": COMMIT}
        self.release["target_commitish"] = BLOB
        with self.assertRaisesRegex(ValueError, "expected release commit"):
            self.reconcile()
        self.download.assert_not_called()

    def test_wrong_asset_url_api_digest_and_download_bytes_never_reach_the_cask(self):
        original_url = self.asset["browser_download_url"]
        self.asset["browser_download_url"] += "?untrusted"
        with self.assertRaisesRegex(ValueError, "must have exactly one uploaded"):
            self.reconcile()
        self.asset["browser_download_url"] = original_url
        self.asset["digest"] = "sha256:" + "0" * 64
        with self.assertRaisesRegex(ValueError, "GitHub asset digest differs"):
            self.reconcile()
        self.download.assert_not_called()
        self.asset["digest"] = f"sha256:{DIGEST}"
        self.download.side_effect = lambda *unused, **kwargs: io.BytesIO(DMG + b" altered")
        with self.assertRaisesRegex(ValueError, "downloaded DMG differs"):
            self.reconcile()
        self.assertEqual(self.api.call_args, call(f"git/ref/tags/{TAG}"))

    def test_rejects_modified_template_same_version_checksum_and_downgrade(self):
        original = self.cask
        cases = (
            (original + 'cask "another" do\nend\n', "differs from the cask template"),
            (original.replace("900-9", "900-10"), "different digest for version"),
            (original.replace("900-9", "900-11"), "would downgrade"),
            (original.replace("2.1.0", "2.10.0"), "would downgrade"),
        )
        for self.cask, message in cases:
            with self.subTest(message=message):
                with self.assertRaisesRegex(ValueError, message):
                    self.reconcile()
                self.assertEqual(self.api.call_args, call("contents/Casks/drill.rb?ref=main"))

    def test_conflict_requires_rereading_the_current_cask(self):
        put_path = "contents/Casks/drill.rb"

        def conflict(path, payload=None):
            if path == put_path:
                raise HTTPError(path, 409, "Conflict", {}, None)
            return self.github_api(path, payload)

        self.api.side_effect = conflict
        with self.assertRaises(HTTPError):
            self.reconcile()
        self.assertEqual(self.api.call_args.args[0], put_path)
        self.assertEqual(self.api.call_args_list[-2], call("contents/Casks/drill.rb?ref=main"))
