#!/usr/bin/env python3
"""Render the static Drill homepage using a GitHub release snapshot."""

import argparse
from base64 import b64encode
from datetime import datetime
from hashlib import sha256
from html import escape
import json
from pathlib import Path
import re
from textwrap import dedent, indent
from urllib.parse import quote


RELEASES = "https://github.com/yatima1460/Drill/releases"
PACKAGE_SECTIONS = {"macos": "Homebrew package", "linux": "AUR link"}
STYLESHEET_LINK = '<link rel="stylesheet" href="styles.css" />'

# Exact filenames keep source archives, checksums and other assets off the homepage.
DOWNLOADS = {
    "macos-x86-64": [
        ("Drill-macos-x86_64.dmg", ".dmg", "macOS Intel", "apple-logo.svg"),
    ],
    "macos-arm64": [
        ("Drill-macos-arm64.dmg", ".dmg", "macOS Apple silicon", "apple-logo.svg"),
    ],
    "windows-x86-64": [
        ("Drill-windows-x86_64.zip", ".zip", "Windows x86-64", "windows-logo.svg"),
    ],
    "linux-x86-64": [
        ("Drill-linux-amd64.deb", ".deb", "Linux x86-64", "debian-logo.svg"),
        ("Drill-linux-x86_64.AppImage", "AppImage", "Linux x86-64", "appimage-logo.svg"),
        ("Drill-linux-x86_64.pkg.tar.zst", ".pkg", "Linux x86-64", "arch-linux-logo.svg"),
    ],
    "linux-arm64": [
        ("Drill-linux-arm64.deb", ".deb", "Linux ARM64", "debian-logo.svg"),
        ("Drill-linux-aarch64.AppImage", "AppImage", "Linux ARM64", "appimage-logo.svg"),
        ("Drill-linux-aarch64.pkg.tar.zst", ".pkg", "Linux ARM64", "arch-linux-logo.svg"),
    ],
}


def replace_once(source, old, new):
    if source.count(old) != 1:
        raise ValueError(f"Expected one homepage template entry for {old!r}")
    return source.replace(old, new, 1)


def release_section(source, name):
    marker = re.compile(
        rf"^(?P<indent> *)<!-- Begin {name} -->\n"
        rf"(?P<body>.*?)^(?P=indent)<!-- End {name} -->\n",
        re.MULTILINE | re.DOTALL,
    )
    sections = list(marker.finditer(source))
    if len(sections) != 1:
        raise ValueError(f"Expected one homepage template section for {name!r}")
    return sections[0]


def render_downloads(cell, assets, tag):
    links = []
    for name, label, platform, icon in DOWNLOADS.get(cell, []):
        if name not in assets:
            continue
        content = f'<img class="os-icon-img" src="{icon}" alt="" /> {label}'
        href = f"{RELEASES}/download/{tag}/{quote(name, safe='')}"
        links.append(
            f'<a class="btn btn-primary btn-with-icon" href="{escape(href)}" target="_blank" rel="noopener noreferrer" '
            f'aria-label="Download {platform} {label} (opens in a new tab)">{content}</a>'
        )
    return " ".join(links) or "Unavailable"


def render_table(assets, tag, packages):
    rows = []
    for platform, label in [
        ("macos", 'macOS <small class="download-note">13 or later</small>'),
        ("windows", "Windows"),
        ("linux", "Linux"),
    ]:
        cells = [f'<th scope="row">{label}</th>']
        for architecture in ["x86-64", "arm64"]:
            cell = f"{platform}-{architecture}"
            downloads = render_downloads(cell, assets, tag)
            cells.append(f'<td><div class="download-cell" id="{cell}">{downloads}</div></td>')
        if package := packages.get(platform):
            cells.append(
                f'<td><div class="download-cell" id="{platform}-packages">\n'
                f'{indent(package, "  ")}\n</div></td>'
            )
        else:
            cells.append("<td>—</td>")
        rows.append(f'<tr data-os="{platform}">\n' + indent("\n".join(cells), "  ") + "\n</tr>")
    headers = "\n".join(
        f'      <th scope="col">{label}</th>'
        for label in ["Platform", "x86-64", "ARM64", "Packages"]
    )
    body = indent("\n".join(rows), "    ")
    return f"""<table class="download-table" id="download-table" aria-label="Drill downloads by platform and architecture">
  <thead>
    <tr>
{headers}
    </tr>
  </thead>
  <tbody>
{body}
  </tbody>
</table>"""


def render_release_date(release, tag):
    title = release.get("name")
    if not isinstance(title, str) or not title.strip():
        title = release["tag_name"]
    link = f'<a href="{RELEASES}/tag/{tag}">{escape(title)}</a>'
    date = release.get("published_at") or release.get("created_at")
    if isinstance(date, str):
        try:
            published = datetime.fromisoformat(date.replace("Z", "+00:00")).date()
        except ValueError:
            pass
        else:
            label = f"{published:%b} {published.day}, {published.year}"
            link += f' · <time datetime="{published.isoformat()}">{label}</time>'
    return f'<p class="release-date" id="release-date">Latest release: {link}</p>'


def render_homepage(source, stylesheet, release):
    if re.search(r"</style", stylesheet, re.IGNORECASE):
        raise ValueError("Homepage stylesheet contains an HTML closing style tag")
    # Hash the complete style element text, including its initial line break.
    embedded_style = "\n" + stylesheet
    digest = b64encode(sha256(embedded_style.encode("utf-8")).digest()).decode("ascii")
    source = replace_once(source, "style-src 'self' ", f"style-src 'sha256-{digest}' ")
    source = replace_once(source, STYLESHEET_LINK, f"<style>{embedded_style}</style>")

    release = release if isinstance(release, dict) else {}
    tag = release.get("tag_name")
    raw_assets = release.get("assets")
    assets = {
        asset["name"]
        for asset in raw_assets
        if isinstance(asset, dict) and isinstance(asset.get("name"), str)
    } if isinstance(raw_assets, list) else set()
    known_assets = {name for downloads in DOWNLOADS.values() for name, *_ in downloads}

    if isinstance(tag, str) and tag.strip() and tag not in {".", ".."} and assets & known_assets:
        tag = quote(tag, safe="")
        packages = {
            platform: dedent(release_section(source, section)["body"]).strip()
            for platform, section in PACKAGE_SECTIONS.items()
        }
        for name, content in [
            ("release downloads", render_table(assets, tag, packages)),
            ("release date", render_release_date(release, tag)),
        ]:
            section = release_section(source, name)
            source = replace_once(source, section[0], indent(content, section["indent"]) + "\n")
    else:
        for name in [*PACKAGE_SECTIONS.values(), "release downloads", "release date"]:
            section = release_section(source, name)
            source = replace_once(source, section[0], section["body"])
    return source


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--stylesheet", type=Path, required=True)
    parser.add_argument("--release-json", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        release = json.loads(args.release_json.read_text(encoding="utf-8")) if args.release_json else None
        homepage = render_homepage(
            args.source.read_text(encoding="utf-8"),
            args.stylesheet.read_text(encoding="utf-8"),
            release,
        )
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(homepage, encoding="utf-8")
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
