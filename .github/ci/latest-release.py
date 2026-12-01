"""Fetch the latest public release fields used to render the Pages homepage."""

import argparse
import hashlib
import json
import os
import sys
from datetime import datetime
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def required_string(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"GitHub release has an invalid {field}")
    return value


def release_timestamp(value, field):
    required_string(value, field)
    timestamp = value[:-1] + "+00:00" if value.endswith("Z") else value
    if datetime.fromisoformat(timestamp).tzinfo is None:
        raise ValueError(f"GitHub release has an invalid {field}")
    return value


def normalize(release):
    if release["draft"] is not False or release["prerelease"] is not False:
        raise ValueError("GitHub latest release must be public and stable")
    name = release["name"]
    published_at = release["published_at"]
    assets = release["assets"]
    if name is not None and not isinstance(name, str):
        raise ValueError("GitHub release has an invalid name")
    if published_at is not None:
        release_timestamp(published_at, "published_at")
    if not isinstance(assets, list):
        raise ValueError("GitHub release has an invalid assets list")
    names = {required_string(asset["name"], "asset name") for asset in assets}
    return {
        "name": name,
        "tag_name": required_string(release["tag_name"], "tag_name"),
        "published_at": published_at,
        "created_at": release_timestamp(release["created_at"], "created_at"),
        "assets": [{"name": asset_name} for asset_name in sorted(names)],
    }


def fetch_latest(api_url, repository, token):
    request = Request(
        f"{api_url}/repos/{repository}/releases/latest",
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {token}",
            "Cache-Control": "no-cache",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    try:
        with urlopen(request, timeout=30) as response:
            return normalize(json.load(response))
    except HTTPError as error:
        if error.code == 404:
            return None
        raise


def snapshot_bytes(release):
    return json.dumps(release, sort_keys=True, separators=(",", ":")).encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="Write normalized release JSON to this file")
    args = parser.parse_args()
    try:
        snapshot = snapshot_bytes(fetch_latest(
            os.environ["GITHUB_API_URL"], os.environ["GITHUB_REPOSITORY"], os.environ["GH_TOKEN"],
        ))
        if args.output is not None:
            args.output.write_bytes(snapshot)
    except (OSError, ValueError, TypeError, KeyError) as error:
        print(f"Could not read the latest GitHub release: {error}", file=sys.stderr)
        return 1
    print(hashlib.sha256(snapshot).hexdigest())
    return 0


if __name__ == "__main__":
    sys.exit(main())
