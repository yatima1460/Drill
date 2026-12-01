"""Reconcile Drill's Homebrew cask with a verified production release."""

import argparse
import base64
import hashlib
import json
import os
import re
import sys
import tomllib
from http.client import HTTPException
from urllib.error import HTTPError
from urllib.request import Request, urlopen


REPOSITORY = "yatima1460/Drill"
CASK_PATH = "Casks/drill.rb"
DMG_NAME = "Drill-macos-arm64.dmg"
DOWNLOAD_ROOT = f"https://github.com/{REPOSITORY}/releases/download"
SIGNING_NOTE = f"Signed {DMG_NAME} SHA-256:"
RELEASE_ID = r"[1-9][0-9]*-[1-9][0-9]*"
APP_VERSION = r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}"
SHA256 = r"[0-9a-f]{64}"
CASK_URL = f"{DOWNLOAD_ROOT}/rust-release-#{{version.csv.second}}/{DMG_NAME}"
CASK_TEMPLATE = f'''cask "drill" do
  version "{{version}}"
  sha256 "{{digest}}"

  url "{CASK_URL}"
  name "Drill"
  desc "File search without indexing"
  homepage "https://drill.software/"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Drill.app"
end
'''
CASK_PATTERN = re.compile(
    re.escape(CASK_TEMPLATE)
    .replace(r"\{version\}", rf"(?P<version>{APP_VERSION},{RELEASE_ID})")
    .replace(r"\{digest\}", rf"(?P<digest>{SHA256})")
)


def github_api(path, payload=None):
    headers = {
        "Accept": "application/vnd.github+json",
        "Cache-Control": "no-cache",
        "X-GitHub-Api-Version": "2022-11-28",
    }
    if token := os.environ.get("GH_TOKEN"):
        headers["Authorization"] = f"Bearer {token}"
    if payload is not None:
        headers["Content-Type"] = "application/json"
    request = Request(
        f"https://api.github.com/repos/{REPOSITORY}/{path}",
        data=json.dumps(payload).encode() if payload is not None else None,
        headers=headers,
        method="PUT" if payload is not None else "GET",
    )
    with urlopen(request, timeout=30) as response:
        return json.load(response)


def release_digest(body):
    lines = body.splitlines() if isinstance(body, str) else []
    notes = [line for line in lines if line.startswith(SIGNING_NOTE)]
    if len(notes) == 1 and notes[0] == lines[0]:
        match = re.fullmatch(rf"{re.escape(SIGNING_NOTE)} ({SHA256})", notes[0])
        if match:
            return match[1]
    raise ValueError("the release lacks a single signing digest at the start of its notes")


def verified_dmg(release, tag, signed_digest):
    download_url = f"{DOWNLOAD_ROOT}/{tag}/{DMG_NAME}"
    assets = [asset for asset in release["assets"] if asset["name"] == DMG_NAME]
    if (len(assets) != 1 or assets[0]["state"] != "uploaded"
            or assets[0]["browser_download_url"] != download_url):
        raise ValueError(f"{tag} must have exactly one uploaded {DMG_NAME} at {download_url}")
    expected = signed_digest if signed_digest is not None else release_digest(release["body"])
    if assets[0]["digest"] != f"sha256:{expected}":
        raise ValueError(f"{tag}'s GitHub asset digest differs from the signed DMG digest")
    with urlopen(download_url, timeout=30) as response:
        if hashlib.file_digest(response, "sha256").hexdigest() != expected:
            raise ValueError(f"{tag}'s downloaded DMG differs from the signed DMG digest")
    return expected


def file_contents(response):
    if response["type"] != "file" or response["encoding"] != "base64":
        raise ValueError(f"GitHub did not return a regular file for {response['path']}")
    return base64.b64decode("".join(response["content"].splitlines()), validate=True).decode()


def version_order(version):
    return tuple(map(int, re.split(r"[.,-]", version)))


def cask_update(current, version, digest):
    match = CASK_PATTERN.fullmatch(current)
    if match is None:
        raise ValueError(f"{CASK_PATH} differs from the cask template")
    if match["version"] == version:
        if match["digest"] != digest:
            raise ValueError(f"{CASK_PATH} has a different digest for version {version}")
        return None
    if version_order(version) <= version_order(match["version"]):
        raise ValueError(f"updating {CASK_PATH} from {match['version']} to {version} would downgrade it")
    version_start, version_end = match.span("version")
    digest_start, digest_end = match.span("digest")
    return (current[:version_start] + version + current[version_end:digest_start]
            + digest + current[digest_end:])


def reconcile(args):
    release_id = re.fullmatch(rf"rust-release-({RELEASE_ID})", args.tag)
    if release_id is None or re.fullmatch(r"[0-9a-f]{40}", args.commit) is None:
        raise ValueError("expected a production release tag and full commit SHA")
    if args.signed_sha256 is not None and re.fullmatch(SHA256, args.signed_sha256) is None:
        raise ValueError("expected the SHA-256 output of the signing job")

    release = github_api("releases/latest")
    latest = release["tag_name"]
    if release["draft"] is not False or release["prerelease"] is not False or not release["published_at"]:
        raise ValueError("GitHub's latest release must be published and stable")
    if latest != args.tag:
        if re.fullmatch(rf"rust-release-{RELEASE_ID}", latest) is None:
            raise ValueError(f"GitHub's latest release {latest!r} is outside the production release series")
        status = github_api(f"compare/{args.commit}...{latest}")["status"]
        if status == "ahead":
            print(f"Skipping {args.tag} because {latest} is the newer production release.")
            return
        raise ValueError(f"{args.tag} is not GitHub's latest release ({latest})")
    tag_ref = github_api(f"git/ref/tags/{args.tag}")["object"]
    if (release["target_commitish"] != args.commit
            or tag_ref["type"] != "commit" or tag_ref["sha"] != args.commit):
        raise ValueError(f"{args.tag} does not target the expected release commit {args.commit}")

    digest = verified_dmg(release, args.tag, args.signed_sha256)
    manifest = file_contents(github_api(f"contents/Cargo.toml?ref={args.commit}"))
    app_version = tomllib.loads(manifest)["package"]["version"]
    if not isinstance(app_version, str) or re.fullmatch(APP_VERSION, app_version) is None:
        raise ValueError(f"expected a stable numeric Cargo package version at {args.commit}")
    version = f"{app_version},{release_id[1]}"
    cask = github_api(f"contents/{CASK_PATH}?ref=main")
    updated = cask_update(file_contents(cask), version, digest)
    if updated is None:
        print(f"{CASK_PATH} already points to {args.tag} with SHA-256 {digest}.")
        return
    if args.dry_run:
        print(f"Would update {CASK_PATH} on main to {version} with SHA-256 {digest}.")
        return
    if cask["path"] != CASK_PATH or re.fullmatch(r"[0-9a-f]{40}", cask["sha"]) is None:
        raise ValueError(f"GitHub did not return the path and blob SHA for {CASK_PATH}")
    result = github_api(f"contents/{CASK_PATH}", {
        "branch": "main",
        "message": f"Update Homebrew cask for {args.tag}",
        "sha": cask["sha"],
        "content": base64.b64encode(updated.encode()).decode("ascii"),
    })
    print(f"Updated {CASK_PATH} to {version} in {result['commit']['html_url']}.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True, help="published production release tag")
    parser.add_argument("--commit", required=True, help="full commit SHA of the production release")
    signing = parser.add_mutually_exclusive_group(required=True)
    signing.add_argument("--signed-sha256", help="SHA-256 supplied by the production signing job")
    signing.add_argument("--recover-published", action="store_true", help="use the digest in the published release notes")
    parser.add_argument("--dry-run", action="store_true", help="verify the release and report any proposed cask update")
    args = parser.parse_args()
    if not args.dry_run and not os.environ.get("GH_TOKEN"):
        parser.error("updating the cask requires GH_TOKEN")
    try:
        reconcile(args)
    except HTTPError as error:
        with error:
            print(f"Could not update the Homebrew cask: {error}", file=sys.stderr)
        if error.code == 409:
            print("Re-run the Homebrew job to read the current cask and retry the update.", file=sys.stderr)
        return 1
    except (OSError, HTTPException, ValueError, TypeError, KeyError) as error:
        print(f"Could not update the Homebrew cask: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
