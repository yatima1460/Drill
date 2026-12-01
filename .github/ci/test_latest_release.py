import hashlib
import io
import json
import runpy
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch
from urllib.error import HTTPError, URLError


SCRIPT = Path(__file__).with_name("latest-release.py")
LATEST_RELEASE = runpy.run_path(str(SCRIPT))
MAIN = LATEST_RELEASE["main"]
API_URL = "https://api.github.example"
REPOSITORY = "example/Drill"
LATEST_URL = f"{API_URL}/repos/{REPOSITORY}/releases/latest"


def release(**overrides):
    return {
        "name": "Drill 1.0",
        "tag_name": "v1.0",
        "published_at": "2026-02-20T12:00:00Z",
        "created_at": "2026-02-20T11:00:00Z",
        "draft": False,
        "prerelease": False,
        "assets": [
            {"name": "Drill.zip", "download_count": 12},
            {"name": "Drill.dmg", "download_count": 34},
        ],
        **overrides,
    }


class LatestRelease(unittest.TestCase):
    def run_helper(self, response, *args):
        env = {"GITHUB_API_URL": API_URL, "GITHUB_REPOSITORY": REPOSITORY, "GH_TOKEN": "fixture"}
        stdout, stderr = io.StringIO(), io.StringIO()
        urlopen = Mock(side_effect=[response])
        with (
            patch.dict("os.environ", env),
            patch("sys.argv", [str(SCRIPT), *args]),
            patch.dict(MAIN.__globals__, {"urlopen": urlopen}),
            redirect_stdout(stdout),
            redirect_stderr(stderr),
        ):
            code = MAIN()
        request = urlopen.call_args.args[0]
        self.assertEqual(request.full_url, LATEST_URL)
        self.assertEqual(request.get_header("Authorization"), "Bearer fixture")
        self.assertEqual(request.get_header("Cache-control"), "no-cache")
        return code, stdout.getvalue().strip(), stderr.getvalue().strip()

    def snapshot(self, payload):
        return self.run_helper(io.BytesIO(json.dumps(payload).encode()))

    def test_fingerprint_ignores_asset_order_duplicates_and_download_counts(self):
        original = self.snapshot(release())
        self.assertEqual(original[0], 0, original[2])
        modified_assets = [
            {"name": "Drill.dmg", "download_count": 86},
            {"name": "Drill.zip", "download_count": 62},
            {"name": "Drill.zip", "download_count": 62},
        ]
        self.assertEqual(self.snapshot(release(assets=modified_assets)), original)

    def test_fingerprint_changes_with_rendered_metadata(self):
        success, fingerprint, _ = self.snapshot(release())
        self.assertEqual(success, 0)
        for override in (
            {"name": None},
            {"tag_name": "v1.1"},
            {"created_at": "2026-02-21T11:00:00Z"},
            {"published_at": None},
            {"assets": []},
        ):
            with self.subTest(override=override):
                success, updated, error = self.snapshot(release(**override))
                self.assertEqual(success, 0, error)
                self.assertNotEqual(updated, fingerprint)

    def test_snapshot_matches_fingerprint(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "release.json"
            value = release()
            code, fingerprint, error = self.run_helper(
                io.BytesIO(json.dumps(value).encode()), "--output", str(output),
            )
            self.assertEqual(code, 0, error)
            snapshot = output.read_bytes()
            self.assertEqual(fingerprint, hashlib.sha256(snapshot).hexdigest())
            self.assertEqual(json.loads(snapshot), {
                "name": value["name"],
                "tag_name": value["tag_name"],
                "published_at": value["published_at"],
                "created_at": value["created_at"],
                "assets": [{"name": "Drill.dmg"}, {"name": "Drill.zip"}],
            })

    def test_only_not_found_allows_no_release(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "release.json"
            code, fingerprint, error = self.run_helper(
                HTTPError(LATEST_URL, 404, "Not Found", {}, None), "--output", str(output),
            )
            self.assertEqual(code, 0, error)
            self.assertEqual(output.read_bytes(), b"null")
            self.assertEqual(fingerprint, hashlib.sha256(b"null").hexdigest())

        for response in (
            HTTPError(LATEST_URL, 403, "Forbidden", {}, None),
            HTTPError(LATEST_URL, 429, "Too Many Requests", {}, None),
            HTTPError(LATEST_URL, 503, "Service Unavailable", {}, None),
            URLError("temporary network failure"),
            io.BytesIO(b"invalid JSON"),
        ):
            with self.subTest(response=response):
                code, fingerprint, error = self.run_helper(response)
                self.assertEqual(code, 1)
                self.assertEqual(fingerprint, "")
                self.assertIn("Could not read the latest GitHub release", error)

    def test_malformed_or_non_public_releases_fail(self):
        for payload in (
            None, {}, release(tag_name=""), release(assets=None), release(assets=[{}]),
            release(published_at="2026-02-20"), release(draft=True), release(prerelease=True),
        ):
            with self.subTest(payload=payload):
                code, fingerprint, error = self.snapshot(payload)
                self.assertEqual(code, 1)
                self.assertEqual(fingerprint, "")
                self.assertIn("Could not read the latest GitHub release", error)


if __name__ == "__main__":
    unittest.main()
