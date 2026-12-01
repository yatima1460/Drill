import unittest
from platforms import ALL, DESKTOP, check_outputs, matches_workflow_paths, scans_source, select


class PlatformRouting(unittest.TestCase):
    def test_web_and_notes(self):
        paths = ["docs/styles.css", "docs/index.html", "docs/releases.js", "docs/screenshot.png",
                 "docs/rust-migration.md", "README.md", "tools/website-ci/package.json",
                 ".github/ci/prepare-jscpd.sh", ".github/ci/windows_resource_smoke.py"]
        for event in ("push", "pull_request"):
            self.assertEqual(select(paths, event), (set(), False))

    def test_mixed_changes(self):
        paths = ["docs/styles.css"] * 3500 + ["native/macos/Permissions.swift"]
        self.assertEqual(select(paths, "pull_request"), ({"macos"}, False))
        self.assertEqual(select(paths, "push"), (ALL, True))

    def test_platform_and_test_inputs(self):
        for path, targets in [
            ("src/assets/roots_windows.txt", {"windows"}),
            ("src/assets/drill.manifest", {"windows"}),
            ("Cargo.lock", ALL),
            ("src/main.rs", ALL),
            ("tools/exe-icon-wasm/tests/fixtures/README.md", set()),
            ("tests/packaged_appimage.rs", {"linux"}),
            ("tools/exe-icon-wasm/src/lib.rs", {"linux"}),
            ("tools/exe-icon-wasm/tests/fixtures/icon-pe64.exe", ALL),
        ]:
            with self.subTest(path=path):
                self.assertEqual(select([path], "pull_request"), (targets, False))
        self.assertEqual(select(["tests/native_ui/linux.py"], "push"), ({"linux"}, False))
        for event in ("push", "pull_request"):
            self.assertEqual(select([".github/ci/ubuntu-apt-get.sh"], event), ({"linux", "windows"}, False))
        for path in [".github/workflows/rust.yml", ".github/ci/platforms.py",
                     "crates/drill-core/src/test_directory.rs"]:
            self.assertEqual(select([path], "push"), (ALL, False))

    def test_duplicate_scan_inputs(self):
        for path in ["docs/index.html", "docs/styles.css", "docs/releases.js", "README.md", "src/new.rs"]:
            self.assertTrue(scans_source(path), path)
        for path in ["docs/screenshot.png", "Cargo.lock", "vendor/example/src/lib.rs"]:
            self.assertFalse(scans_source(path), path)

    def test_native_adapter_routing(self):
        for path, targets in [
            ("crates/drill-gtk/src/linux_app_catalog.c", {"linux"}),
            ("crates/drill-windows/src/lib.rs", {"windows"}),
            ("crates/drill-desktop/src/model.rs", DESKTOP),
            ("crates/drill-desktop/include/DrillDesktop.h", DESKTOP),
        ]:
            with self.subTest(path=path):
                self.assertEqual(select([path], "pull_request"), (targets, False))
                self.assertEqual(select([path], "push"), (ALL, True))
        for path, targets in [
            ("crates/drill-gtk/src/desktop_theme_test.c", {"linux"}),
            ("crates/drill-windows/tests/native_window.c", {"windows"}),
            ("crates/drill-desktop/tests/search.rs", DESKTOP),
            ("scripts/test-wine-linux.sh", {"windows"}),
            ("scripts/wine-runner.sh", {"windows"}),
            ("scripts/test-native-ui-windows.ps1", {"windows"}),
            ("scripts/test-native-ui-linux.sh", {"linux"}),
        ]:
            with self.subTest(path=path):
                for event in ("pull_request", "push"):
                    self.assertEqual(select([path], event), (targets, False))

    def test_manual_validation(self):
        self.assertEqual(select([], "workflow_dispatch"), (ALL, False))

    def test_swift_product_changes_package_the_official_app(self):
        for path in ["native/macos/DrillApp.swift", "native/macos/Bridge.h", "crates/drill-swift/Cargo.toml",
                     "crates/drill-swift/include/DrillIcon.h", "crates/drill-swift/src/lib.rs",
                     "scripts/build-swift-ui.py", "src/assets/drill-macos.icns"]:
            with self.subTest(path=path):
                self.assertEqual(select([path], "pull_request"), ({"macos"}, False))
                self.assertEqual(select([path], "push"), (ALL, True))

    def test_swift_validation_only_changes(self):
        for path in ["native/macos/tests/TableChecks.swift", "crates/drill-swift/tests/search.rs",
                     "Start Drill.command", "Run UI Tests.command",
                     "scripts/launcher-env.sh", "scripts/bench-swift-ui.py"]:
            for event in ("pull_request", "push"):
                with self.subTest(path=path, event=event):
                    self.assertEqual(select([path], event), ({"macos"}, False))
        for path in ["scripts/bench-linker.py", "scripts/bench-clean-build.py"]:
            for event in ("pull_request", "push"):
                self.assertEqual(select([path], event), (ALL, False))
        self.assertEqual(select(["Makefile"], "push"), (ALL, False))
        self.assertEqual(select(["native/macos/README.md", "crates/drill-swift/README.md"], "push"),
                         (set(), False))

    def test_shared_search_and_native_desktop_model_routing(self):
        for path in ["crates/drill-query/src/lib.rs", "crates/drill-core/src/lib.rs",
                     "crates/drill-core/src/priority.rs", "crates/drill-icons/src/lib.rs",
                     "src/assets/exe-icon.wasm", "src/assets/appimage-icon.wasm"]:
            self.assertEqual(select([path], "pull_request"), (ALL, False), path)
        for path in ["crates/drill-desktop/src/result_order.rs", "crates/drill-desktop/src/search.rs"]:
            self.assertEqual(select([path], "pull_request"), (DESKTOP, False), path)
            self.assertEqual(select([path], "push"), (ALL, True), path)
        outputs = check_outputs(["native/macos/SearchWindow.swift", "crates/drill-icons/src/lib.rs"], "push")
        self.assertEqual({key for key, value in outputs.items() if value}, ALL | {"release", "duplicates"})

    def test_windows_system_search_preserves_pr_path_selection(self):
        for path in [
            ".github/workflows/windows-search.yml",
            ".github/ci/windows_resource_smoke.py",
            ".cargo/config.toml",
            "Cargo.lock",
            "crates/drill-core/src/lib.rs",
            "crates/drill-windows/README.md",
            "tests/native_ui/fixtures/mac-bundles/example/Contents/Info.plist",
            "src/assets/roots_mac.txt",
            "src/assets/drill-macos.png",
        ]:
            with self.subTest(path=path):
                self.assertTrue(check_outputs([path], "pull_request")["windows-search"])
                self.assertFalse(check_outputs([path], "push")["windows-search"])
        for path in [
            ".github/workflows/rust.yml",
            "native/macos/DrillApp.swift",
            "crates/drill-gtk/src/lib.rs",
            "crates/drill-core-example/src/lib.rs",
            "src/assets/roots_subdir/windows.txt",
            "src/assets/nested/roots_windows.txt",
        ]:
            with self.subTest(path=path):
                self.assertFalse(check_outputs([path], "pull_request")["windows-search"])
        self.assertFalse(check_outputs([], "workflow_dispatch")["windows-search"])

    def test_workflow_globs_apply_ordered_filters_per_file(self):
        patterns = ("**/*.sh", "!vendor/**", "vendor/keep.sh")
        self.assertTrue(matches_workflow_paths("launch.sh", patterns))
        self.assertTrue(matches_workflow_paths("scripts/nested/launch.sh", patterns))
        self.assertTrue(matches_workflow_paths("vendor/keep.sh", patterns))
        self.assertFalse(matches_workflow_paths("vendor/nested/keep.sh", patterns))
        self.assertFalse(matches_workflow_paths("launch.sh.bak", patterns))
        self.assertFalse(matches_workflow_paths("docs/deep/asset.svg", ("docs/*.svg",)))

    def test_automatic_linux_checks(self):
        fixtures = {
            "Cargo.toml": {"mutations", "offline-source"},
            "crates/drill-core/src/file_filter.rs": {"mutations", "proofs"},
            "crates/drill-core/README.md": set(),
            "crates/drill-swift/Cargo.toml": {"offline-source"},
            "vendor/jscpd/rust/Cargo.lock": set(),
            "vendor/other/Cargo.lock": {"offline-source"},
            "vendor/example/build.sh": set(),
            "Start Drill.command": {"shellcheck"},
            "scripts/test-mutants.sh": {"shellcheck", "mutations"},
            ".github/workflows/source-quality.yml": {"shellcheck"},
            "docs/index.html": {"website"},
            "docs/sub/asset.avif": {"website"},
            "docs/CNAME": {"website"},
            "docs/sub/robots.txt": set(),
            "docs/index.markdown": set(),
            "tools/website-ci/package.json": {"website"},
        }
        jobs = {"mutations", "proofs", "shellcheck", "offline-source", "website"}
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                outputs = check_outputs([path], "pull_request")
                self.assertEqual({job for job in jobs if outputs[job]}, expected)
        outputs = check_outputs(["vendor/example/build.sh", "scripts/test-mutants.sh"], "pull_request")
        self.assertTrue(outputs["shellcheck"])

    def test_automatic_linux_checks_on_main(self):
        self.assertTrue(check_outputs(["scripts/example.sh"], "push")["shellcheck"])
        self.assertFalse(check_outputs(["vendor/example/build.sh"], "push")["shellcheck"])
        outputs = check_outputs(["Cargo.toml", "Makefile"], "push")
        for job in ("mutations", "proofs", "offline-source"):
            self.assertFalse(outputs[job], job)

    def test_pages_and_website_main_routing(self):
        for paths, expected in [
            (["docs/index.html"], {"pages"}),
            (["docs/verification.md", "src/main.rs"], {"pages"}),
            (["docs/index.html", "tests/native_ui/linux.py"], {"pages"}),
            ([".github/workflows/pages.yml", "src/main.rs"], {"pages"}),
            ([".github/workflows/pages-build.yml"], {"pages"}),
            ([".github/actions/publish-pages/action.yml"], {"pages"}),
            ([".github/ci/check-pages-main.sh"], {"pages"}),
            ([".github/ci/latest-release.py"], {"pages"}),
            (["tools/website-ci/render-release.py"], {"pages", "pages-force-validate"}),
            (["tools/website-ci/package.json"], {"pages", "pages-force-validate"}),
            ([".github/workflows/website.yml"], {"pages", "pages-force-validate"}),
            (["docs/README.MARKDOWN", "tools/website-ci/package.json"], {"pages", "pages-force-validate"}),
            ([".github/workflows/pages.yml", ".github/workflows/website.yml"], {"pages", "pages-force-validate"}),
            (["tools/website-ci-extra/package.json", "docs-extra/index.html"], set()),
        ]:
            with self.subTest(paths=paths):
                outputs = check_outputs(paths, "push")
                jobs = {"website", "pages", "pages-force-validate"}
                self.assertEqual({job for job in jobs if outputs[job]}, expected)

    def test_pages_only_runs_automatically_on_push(self):
        paths = ["docs/index.html", ".github/workflows/pages.yml", "tools/website-ci/package.json"]
        for event in ("pull_request", "workflow_dispatch"):
            with self.subTest(event=event):
                outputs = check_outputs(paths, event)
                self.assertFalse(outputs["pages"])
                self.assertFalse(outputs["pages-force-validate"])
                self.assertEqual(outputs["website"], event == "pull_request")

    def test_detector_source_runs_only_the_duplicate_check(self):
        for event in ("pull_request", "push"):
            for path in ("vendor/jscpd/rust/Cargo.lock", "vendor/jscpd/rust/crates/cpd/src/main.rs"):
                selected = check_outputs([path], event)
                self.assertEqual({key for key, active in selected.items() if active}, {"duplicates"})

    def test_duplicate_gate_runs_for_every_platform_build(self):
        for event in ("pull_request", "push"):
            for path in ("Cargo.lock", "src/assets/exe-icon.wasm", "src/assets/drill.ico"):
                self.assertTrue(check_outputs([path], event)["duplicates"], path)
            self.assertFalse(check_outputs(["docs/screenshot.png"], event)["duplicates"])
        self.assertTrue(check_outputs([], "workflow_dispatch")["duplicates"])


if __name__ == "__main__":
    unittest.main()
