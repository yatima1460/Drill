"""Choose checks from all paths in a PR or main push."""
import os
import re
import subprocess
from pathlib import Path


ALL = {"linux", "windows", "macos"}
DESKTOP = {"linux", "windows"}

SHELL_PATHS = (
    "**/*.sh",
    "**/*.command",
    "!vendor/**",
    ".github/workflows/source-quality.yml",
)
WEBSITE_TOOL_PATHS = (
    "tools/website-ci/**",
    ".github/workflows/website.yml",
)
PULL_REQUEST_PATHS = {
    "windows-search": (
        ".github/workflows/windows-search.yml",
        ".cargo/**",
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        "src/assets/drill.ico",
        "src/assets/drill.rc",
        "src/assets/drill.manifest",
        ".github/ci/windows_resource_smoke.py",
        "rust-toolchain.toml",
        "crates/drill-core/**",
        "crates/drill-query/**",
        "crates/drill-windows/**",
        "crates/drill-desktop/**",
        "crates/drill-icons/**",
        "tests/native_ui/fixtures/mac-bundles/**",
        "src/assets/exe-icon.wasm",
        "src/assets/appimage-icon.wasm",
        "src/assets/drill-macos.png",
        # drill-core embeds all three root lists at compile time.
        "src/assets/roots_*.txt",
        "src/main.rs",
    ),
    "mutations": (
        ".github/workflows/verification.yml",
        ".github/ci/ubuntu-apt-get.sh",
        ".cargo/**",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "build.rs",
        "Makefile",
        "scripts/test-mutants.sh",
        "verification/tools.env",
        # cargo-mutants runs the unmodified tests in each package before mutating.
        "src/**",
        "tests/**",
        "crates/drill-core/**",
        "crates/drill-query/**",
        "crates/drill-icons/**",
        "crates/drill-gtk/**",
        "crates/drill-desktop/**",
        "crates/drill-windows/**",
        "tools/appimage-icon-wasm/**",
        "tools/exe-icon-wasm/**",
        "!**/*.md",
    ),
    "proofs": (
        ".github/workflows/proofs.yml",
        ".cargo/**",
        "rust-toolchain.toml",
        "Makefile",
        "verification/**",
        # Modules imported directly by verification/proofs.rs.
        "crates/drill-core/src/file_filter.rs",
        "crates/drill-desktop/src/result_order.rs",
        "tools/appimage-icon-wasm/src/bounds.rs",
        "tools/exe-icon-wasm/src/resource.rs",
    ),
    "shellcheck": SHELL_PATHS,
    "offline-source": (
        "scripts/package-offline-source.sh",
        "scripts/build-swift-ui.py",
        ".github/workflows/offline-source.yml",
        ".github/ci/ubuntu-apt-get.sh",
        "**/Cargo.toml",
        "**/Cargo.lock",
        "!vendor/jscpd/**",
        ".cargo/**",
        "rust-toolchain.toml",
    ),
    "website": (
        *(f"docs/**/*.{extension}" for extension in (
            "html", "css", "js", "mjs", "svg", "png", "jpg", "jpeg",
            "webp", "avif", "gif", "ico", "woff", "woff2", "ttf", "webmanifest", "json",
        )),
        "docs/CNAME",
        "docs/robots.txt",
        *WEBSITE_TOOL_PATHS,
    ),
}
PUSH_PATHS = {
    "shellcheck": SHELL_PATHS,
    "website": WEBSITE_TOOL_PATHS,
    "pages": (
        "docs/**",
        "tools/website-ci/render-release.py",
        ".github/workflows/pages.yml",
        ".github/workflows/pages-build.yml",
        ".github/actions/publish-pages/**",
        ".github/ci/check-pages-main.sh",
        ".github/ci/latest-release.py",
    ),
}


def route(path):
    """Return affected build jobs and whether the installed product can change."""
    if path.endswith(".md") or path.startswith("vendor/jscpd/"):
        return set(), False
    if path.startswith(("native/macos/", "crates/drill-swift/")):
        return {"macos"}, "/tests/" not in path
    if path in {"scripts/build-swift-ui.py", "src/assets/drill-macos.icns", "src/assets/roots_mac.txt"}:
        return {"macos"}, True
    if path.startswith(("scripts/package-macos", "scripts/sign-macos", "scripts/macos-dmg/")):
        return {"macos"}, True
    if path.endswith(".command") or path in {"scripts/launcher-env.sh", "scripts/bench-swift-ui.py"}:
        return {"macos"}, False
    if path in {"Makefile", ".github/workflows/rust.yml", ".github/ci/platforms.py",
                ".github/ci/test_platforms.py", "crates/drill-core/src/test_directory.rs",
                "scripts/bench-clean-build.py", "scripts/bench-linker.py"}:
        return ALL, False
    if path in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "src/main.rs"} or path.startswith(".cargo/"):
        return ALL, True
    if path == "tests/packaged_appimage.rs" or path.startswith((
        "tests/native_ui/linux", "scripts/test-native-ui-linux", "scripts/test-appimage-open",
    )):
        return {"linux"}, False
    if path in {"scripts/test-wine-linux.sh", "scripts/wine-runner.sh", "scripts/test-native-ui-windows.ps1"}:
        return {"windows"}, False
    if path == ".github/ci/ubuntu-apt-get.sh" or path.startswith("tests/"):
        return DESKTOP, False
    if path in {"scripts/package-linux.sh", "src/assets/roots_linux.txt"}:
        return {"linux"}, True
    if path in {"build.rs", "src/assets/drill.ico", "src/assets/drill.rc", "src/assets/drill.manifest",
                "src/assets/roots_windows.txt"}:
        return {"windows"}, True
    if path.startswith("crates/drill-gtk/"):
        return {"linux"}, "/tests/" not in path and not path.endswith("_test.c")
    if path.startswith("crates/drill-windows/"):
        return {"windows"}, "/tests/" not in path
    if path.startswith("crates/drill-desktop/"):
        return DESKTOP, "/tests/" not in path
    if path.startswith(("tools/exe-icon-wasm/", "tools/appimage-icon-wasm/")):
        # Linux rebuilds the guests. Every desktop embeds the Wasm and exercises its fixtures.
        return (ALL if "/tests/fixtures/" in path else {"linux"}), False
    if path in {"LICENSE", "scripts/wait-release-artifacts.sh"} or path.startswith(("src/", "crates/")):
        return ALL, "/tests/" not in path
    return set(), False


def select(paths, event):
    platforms = set()
    product = False
    for path in paths:
        jobs, shipped = route(path)
        platforms.update(jobs)
        product |= shipped
    release = event == "push" and product
    # Every release takes all platform downloads from the same tested commit.
    if release or event == "workflow_dispatch":
        platforms.update(ALL)
    return platforms, release


def scans_source(path):
    if path.startswith("vendor/jscpd/"):
        return True
    if path.startswith("vendor/") or path.rsplit("/", 1)[-1] == "Cargo.lock":
        return False
    if path in {"tools/website-ci/package-lock.json",
                "src/assets/drill.svg", "src/assets/drill-macos.svg", "docs/drill.svg"}:
        return False
    return not path.lower().endswith((".png", ".ico", ".icns", ".ttf", ".woff", ".woff2",
                                      ".wasm", ".exe", ".appimage", ".bin", ".jpg", ".webp"))


def matches_workflow_paths(path, patterns):
    """Match the workflow filters' ordered exclusions and repository-relative globs."""
    included = False
    for pattern in patterns:
        glob = re.escape(pattern.removeprefix("!"))
        glob = glob.replace(r"\*\*/", "(?:.*/)?").replace(r"\*\*", ".*").replace(r"\*", "[^/]*")
        if re.fullmatch(glob, path, re.DOTALL):
            included = not pattern.startswith("!")
    return included


def changed_paths(event):
    if event == "workflow_dispatch":
        return []
    before, after = os.environ["BEFORE"], os.environ["AFTER"]
    if event == "pull_request":
        before = subprocess.check_output(["git", "merge-base", before, after], text=True).strip()
    if set(before) == {"0"}:  # A newly created branch has no previous tree.
        before = subprocess.check_output(["git", "hash-object", "-t", "tree", "--stdin"], input=b"").decode().strip()
    raw = subprocess.check_output(["git", "diff", "--no-renames", "--name-only", "-z", before, after, "--"])
    return [os.fsdecode(path) for path in raw.split(b"\0") if path]


def check_outputs(paths, event):
    platforms, release = select(paths, event)
    values = {platform: platform in platforms for platform in sorted(ALL)}
    values["release"] = release
    workflow_paths = {"pull_request": PULL_REQUEST_PATHS, "push": PUSH_PATHS}.get(event, {})
    for job in sorted(PULL_REQUEST_PATHS.keys() | PUSH_PATHS.keys()):
        patterns = workflow_paths.get(job, ())
        values[job] = bool(patterns) and any(matches_workflow_paths(path, patterns) for path in paths)
    # When publishing the site, run any required website validation inside the Pages workflow.
    values["pages-force-validate"] = values["pages"] and values["website"]
    values["website"] = values["website"] and not values["pages"]
    values["duplicates"] = bool(platforms) or any(map(scans_source, paths))
    return values


if __name__ == "__main__":
    event = os.environ["GITHUB_EVENT_NAME"]
    values = check_outputs(changed_paths(event), event)
    outputs = "".join(f"{key}={str(value).lower()}\n" for key, value in values.items())
    print(outputs, end="")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a") as output:
        output.write(outputs)
