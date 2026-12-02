"""Verify the macOS About panel's release metadata in a signed test bundle."""
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
import plistlib
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
SPEC = spec_from_file_location("build_swift_ui", ROOT / "scripts/build-swift-ui.py")
BUILDER = module_from_spec(SPEC)
SPEC.loader.exec_module(BUILDER)
COMMIT = "0123456789abcdef0123456789abcdef01234567"


class AboutBundleTests(unittest.TestCase):
    def test_signed_release_shows_full_identity(self):
        env = {"DRILL_RELEASE_NUMBER": "1234", "DRILL_RELEASE_COMMIT": COMMIT}
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            executable = output / "Drill"
            probe = Path(__file__).with_name("fixtures") / "AboutPanelProbe.swift"
            subprocess.run(["xcrun", "swiftc", "-module-cache-path", output / "sdk-modules",
                            probe, "-o", executable], check=True)
            credits = BUILDER.build_credits(ROOT, env)
            app = BUILDER.bundle(output, executable, "2.0.0", credits)
            subprocess.run(["codesign", "--verify", "--strict", app], check=True)
            with (app / "Contents/Info.plist").open("rb") as file:
                info = plistlib.load(file)
            self.assertEqual(info["CFBundleShortVersionString"], "2.0.0")
            self.assertEqual(info["CFBundleVersion"], "2.0.0")
            subprocess.run([app / "Contents/MacOS/Drill", "Release 1234", f"Commit {COMMIT}"],
                           check=True)

    def test_development_worktree_reports_checked_out_commit(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            subprocess.run(["git", "init", "-q", repo], check=True)
            git = ["git", "-C", repo]
            subprocess.run([*git, "-c", "user.name=Drill Test", "-c", "user.email=drill@example.invalid",
                            "commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "Fixture"], check=True)
            commit = subprocess.check_output([*git, "rev-parse", "HEAD"], text=True).strip()
            worktree = repo / "worktree"
            subprocess.run([*git, "worktree", "add", "-q", "--detach", worktree], check=True)
            self.assertTrue((worktree / ".git").is_file())
            credits = BUILDER.build_credits(worktree, {})
            self.assertIn("Development build", credits)
            self.assertIn(f"Commit {commit}", credits)

            archive = repo / "source-archive"
            archive.mkdir()
            credits = BUILDER.build_credits(archive, {})
            self.assertIn("Development build", credits)
            self.assertIn("Commit unavailable", credits)
            self.assertNotIn(commit, credits)

    def test_empty_workflow_variables_use_development_metadata(self):
        env = {"DRILL_RELEASE_NUMBER": "", "DRILL_RELEASE_COMMIT": ""}
        self.assertEqual(BUILDER.build_credits(ROOT, env), BUILDER.build_credits(ROOT, {}))

    def test_malformed_or_partial_release_metadata_fails(self):
        for release, commit in [("0", COMMIT), ("-1", COMMIT), ("12\n", COMMIT), ("12", COMMIT[:7]),
                                ("12", "g" * 40), ("12", ""), ("", COMMIT)]:
            with self.subTest(release=release, commit=commit):
                env = {"DRILL_RELEASE_NUMBER": release, "DRILL_RELEASE_COMMIT": commit}
                with self.assertRaisesRegex(ValueError, "DRILL_RELEASE_NUMBER.*DRILL_RELEASE_COMMIT"):
                    BUILDER.build_credits(ROOT, env)


if __name__ == "__main__":
    unittest.main()
