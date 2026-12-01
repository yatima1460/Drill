import os
import subprocess
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("check-pages-main.sh").resolve()


class PagesFreshness(unittest.TestCase):
    def git(self, repo, *args):
        return subprocess.check_output(
            ["git", "-C", str(repo), *args], text=True, stderr=subprocess.PIPE,
        ).strip()

    def commit(self, repo, path, content):
        file = repo / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(content)
        self.git(repo, "add", path)
        self.git(repo, "-c", "user.name=Pages Test", "-c", "user.email=pages@example.test",
                 "-c", "commit.gpgsign=false", "commit", "-m", path)

    def verify_deploy(self, checkout, event="push", attempt="1", force=False):
        env = os.environ | {
            "GITHUB_EVENT_NAME": event,
            "GITHUB_RUN_ATTEMPT": attempt,
            "FORCE_VALIDATE": str(force).lower(),
        }
        return subprocess.run(
            ["bash", str(SCRIPT)], cwd=checkout, env=env, text=True, capture_output=True,
        )

    def test_static_release_inputs_are_always_checked(self):
        for path in ("tools/website-ci/render-release.py", ".github/ci/latest-release.py"):
            with self.subTest(path=path), tempfile.TemporaryDirectory() as directory:
                main = Path(directory) / "main"
                checkout = Path(directory) / "checkout"
                self.git(directory, "init", "-b", "main", str(main))
                self.commit(main, path, "Artifact input")
                self.git(directory, "clone", str(main), str(checkout))
                self.assertEqual(self.verify_deploy(checkout).returncode, 0)
                self.commit(main, path, "New main input")
                result = self.verify_deploy(checkout)
                self.assertEqual(result.returncode, 1)
                self.assertIn("A newer version of the site is already on main.", result.stderr)

    def test_deployment_freshness(self):
        with tempfile.TemporaryDirectory() as directory:
            main = Path(directory) / "main"
            checkout = Path(directory) / "checkout"
            self.git(directory, "init", "-b", "main", str(main))
            self.commit(main, "docs/index.html", "Tested site")
            self.git(directory, "clone", str(main), str(checkout))
            self.assertEqual(self.verify_deploy(checkout).returncode, 0)
            self.commit(main, "src/main.rs", "Unrelated app change")
            self.assertEqual(self.verify_deploy(checkout).returncode, 0)
            self.commit(main, "tools/website-ci/package.json", "New validation tools")
            self.assertEqual(self.verify_deploy(checkout).returncode, 0)
            for arguments in ({"event": "workflow_dispatch"}, {"attempt": "2"}, {"force": True}):
                with self.subTest(arguments=arguments):
                    result = self.verify_deploy(checkout, **arguments)
                    self.assertEqual(result.returncode, 1)
                    self.assertIn("A newer version of the site is already on main.", result.stderr)
            self.commit(main, "docs/index.html", "New site")
            result = self.verify_deploy(checkout)
            self.assertEqual(result.returncode, 1)
            self.assertIn("A newer version of the site is already on main.", result.stderr)


if __name__ == "__main__":
    unittest.main()
