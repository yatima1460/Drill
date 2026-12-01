import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { globSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parse, walk } from "css-tree";
import { HtmlValidate } from "html-validate";
import { parseHTML } from "linkedom";

const site = new URL("../../docs/", import.meta.url);
const root = resolve(fileURLToPath(site));
const localFile = (path) => readFileSync(new URL(path, site), "utf8");
const origin = new URL("https://" + localFile("CNAME").trim()).origin;

function checkLocal(ref, page) {
  const url = new URL(ref, new URL(page, origin));
  if (url.origin !== origin) return;
  const path = resolve(root, "." + decodeURIComponent(url.pathname));
  assert(path === root || path.startsWith(root + sep), `${page}: invalid path ${ref}`);
  const target = url.pathname.endsWith("/") ? join(path, "index.html") : path;
  assert(statSync(target, { throwIfNoEntry: false })?.isFile(), `${page}: missing ${ref}`);
}

function checkLinks(document, page) {
  for (const element of document.querySelectorAll("[src], [href]")) {
    checkLocal(element.getAttribute("src") ?? element.getAttribute("href"), page);
  }
}

function checkStylesheetLinks(css, page) {
  walk(parse(css), {
    visit: "Url",
    enter(node) { checkLocal(node.value, page); },
  });
}

function checkScriptFree(document) {
  assert.equal(document.querySelectorAll("script").length, 0);
  for (const element of document.querySelectorAll("*")) {
    for (const attribute of element.attributes) {
      assert.doesNotMatch(attribute.name, /^on/i);
      if (["action", "formaction", "href", "src"].includes(attribute.name)) {
        assert.doesNotMatch(attribute.value, /^\s*javascript:/i);
      }
    }
  }
}

for (const page of globSync("**/*.html", { cwd: site })) {
  const { document } = parseHTML(localFile(page));
  checkScriptFree(document);
  // Jekyll resolves layout URLs when it builds the Markdown pages.
  if (!page.startsWith("_layouts" + sep)) checkLinks(document, page);
}
for (const file of globSync("**/*.css", { cwd: site })) {
  checkStylesheetLinks(localFile(file), file);
}

// Exercise the same renderer as the Pages build without contacting GitHub.
const aur = "https://aur.archlinux.org/packages/drill-search";
const releases = "https://github.com/yatima1460/Drill/releases";
const cells = ["macos-x86-64", "macos-arm64", "windows-x86-64", "windows-arm64", "linux-x86-64", "linux-arm64"];
const olderRelease = {
  "macos-arm64": ["Drill-macos-arm64.dmg"],
  "windows-x86-64": ["Drill-windows-x86_64.zip"],
  "linux-x86-64": ["Drill-linux-amd64.deb", "Drill-linux-x86_64.AppImage", "Drill-linux-x86_64.pkg.tar.zst"],
};
const fullRelease = {
  ...olderRelease,
  "macos-x86-64": ["Drill-macos-x86_64.dmg"],
  "linux-arm64": ["Drill-linux-arm64.deb", "Drill-linux-aarch64.AppImage", "Drill-linux-aarch64.pkg.tar.zst"],
};
const partialRelease = {
  "linux-arm64": ["Drill-linux-aarch64.AppImage"],
};
const unknown = ["Drill-windows-arm64.zip", "Drill-linux-arm64.AppImage", "Drill-linux-arm64.deb.sha256"];
const extensionLabels = {
  "macos-x86-64": [".dmg", "macOS Intel", "apple-logo.svg"],
  "macos-arm64": [".dmg", "macOS Apple silicon", "apple-logo.svg"],
  "windows-x86-64": [".zip", "Windows x86-64", "windows-logo.svg"],
};

function checkAur(document, container) {
  const links = document.querySelectorAll(`a[href="${aur}"]`);
  assert.equal(links.length, 1);
  const [link] = links;
  assert.equal(container.querySelector("#aur-download"), link);
  assert.equal(link.getAttribute("target"), "_blank");
  assert.equal(link.getAttribute("rel"), "noopener noreferrer");
  assert.match(link.getAttribute("aria-label"), /opens in a new tab/);
  assert.equal(link.querySelector("svg").getAttribute("aria-hidden"), "true");
}

function checkBrew(document, container) {
  const selector = 'button[popovertarget="brew-commands"]';
  assert.equal(document.querySelectorAll(selector).length, 1);
  const button = container.querySelector(selector);
  assert.equal(button.getAttribute("type"), "button");
  assert.equal(button.textContent.trim(), "brew");
  assert.equal(button.querySelector("img").getAttribute("src"), "homebrew-logo.svg");
  assert.equal(button.querySelector("img").getAttribute("alt"), "");
  assert.equal(document.querySelectorAll("#brew-commands").length, 1);
  const commands = container.querySelector("section#brew-commands[popover]");
  assert.equal(commands.querySelector("code").textContent, [
    "brew tap yatima1460/drill https://github.com/yatima1460/Drill.git",
    "brew install --cask yatima1460/drill/drill",
  ].join("\n"));
}

function checkFallback(document) {
  const fallback = document.querySelector("#release-fallback");
  assert.equal(fallback.hidden, false);
  assert.ok(fallback.querySelector(`a[href="${releases}/latest"]`));
  assert.equal(document.querySelector("#download-table"), null);
  assert.equal(document.querySelector("#release-date a").getAttribute("href"), releases + "/latest");
  checkAur(document, fallback);
  checkBrew(document, fallback);
}

checkFallback(parseHTML(localFile("index.html")).document);

const temp = mkdtempSync(join(tmpdir(), "drill-website-"));
const source = join(root, "index.html");
const stylesheet = join(root, "styles.css");
const renderer = fileURLToPath(new URL("render-release.py", import.meta.url));
const jsonFile = join(temp, "release.json");
const output = join(temp, "site", "index.html");
const validator = new HtmlValidate(JSON.parse(readFileSync(new URL("htmlvalidate.json", import.meta.url), "utf8")));

async function renderRelease(release, css = stylesheet) {
  const args = [renderer, "--source", source, "--stylesheet", css, "--output", output];
  if (release !== undefined) {
    writeFileSync(jsonFile, JSON.stringify(release));
    args.push("--release-json", jsonFile);
  }
  execFileSync("python3", args);
  const html = readFileSync(output, "utf8");
  const report = await validator.validateString(html, output);
  assert.ok(report.valid, JSON.stringify(report.results, null, 2));
  const { document } = parseHTML(html);
  assert.equal(document.querySelector(".release-feed a").getAttribute("href"), releases + ".atom");
  assert.equal(document.querySelector('link[href="styles.css"]'), null, "layout CSS must ship inside the generated HTML");
  const style = document.querySelector("style").textContent;
  assert.equal(style, "\n" + readFileSync(css, "utf8"));
  const hash = createHash("sha256").update(style).digest("base64");
  const csp = document.querySelector('meta[http-equiv="Content-Security-Policy"]').content;
  assert.ok(csp.includes(`style-src 'sha256-${hash}' `));
  assert.doesNotMatch(csp, /connect-src|script-src|api\.github\.com/);
  checkScriptFree(document);
  checkLinks(document, "index.html");
  checkStylesheetLinks(style, "index.html");
  return document;
}

async function checkRelease(expected, title) {
  const assets = [...Object.values(expected).flat().reverse(), ...unknown].map(name => ({
    name, browser_download_url: "https://example.com/ignored",
  }));
  assets.push(assets[0], null, {});
  const release = {
    name: title,
    tag_name: "test/v1&preview",
    created_at: "2026-10-25T13:35:51Z",
    published_at: "2026-11-27T13:35:51Z",
    assets,
  };
  const document = await renderRelease(release);
  const table = document.querySelector("#download-table");
  assert.equal(table.hidden, false);
  assert.equal(document.querySelector("#release-fallback"), null);
  assert.equal(document.querySelector("#release-date a").getAttribute("href"), releases + "/tag/test%2Fv1%26preview");
  assert.equal(document.querySelector("#release-date a").textContent, title || release.tag_name);
  const date = document.querySelector("#release-date time");
  assert.equal(date.getAttribute("datetime"), "2026-11-27");
  assert.equal(date.textContent, "Nov 27, 2026");
  assert.match(document.querySelector("#release-date").textContent, /Nov 27, 2026$/);
  assert.deepEqual(Array.from(table.querySelectorAll('th[scope="col"]'), th => th.textContent), ["Platform", "x86-64", "ARM64", "Packages"]);
  const rows = table.querySelectorAll("tbody tr");
  assert.deepEqual(Array.from(rows, row => row.children.length), [4, 4, 4]);
  checkAur(document, table.querySelector('[data-os="linux"] td:last-child'));
  checkBrew(document, table.querySelector('[data-os="macos"] td:last-child'));
  assert.match(table.querySelector('[data-os="macos"] th').textContent, /macOS 13 or later/);
  assert.doesNotMatch(table.textContent, /Your OS/);
  const actualCells = table.querySelectorAll("td .download-cell:not(#linux-packages, #macos-packages)");
  assert.deepEqual(Array.from(actualCells, cell => cell.id), cells);
  for (const cell of actualCells) {
    const links = Array.from(cell.querySelectorAll("a"));
    assert.deepEqual(links.map(link => link.getAttribute("href")), (expected[cell.id] ?? []).map(name => `${releases}/download/test%2Fv1%26preview/${name}`), cell.id);
    if (!links.length) assert.equal(cell.textContent, "Unavailable", cell.id);
    if (links.length && extensionLabels[cell.id]) {
      const [extension, platform, icon] = extensionLabels[cell.id];
      assert.equal(links[0].textContent.trim(), extension);
      assert.equal(links[0].querySelector("img").getAttribute("src"), icon);
      assert.equal(links[0].querySelector("img").getAttribute("alt"), "");
      assert.equal(links[0].getAttribute("aria-label"), `Download ${platform} ${extension} (opens in a new tab)`);
    }
  }
}

try {
  await checkRelease(olderRelease);
  await checkRelease(fullRelease, 'Preview <em>release</em> & "notes"');
  await checkRelease(partialRelease, "Partial release");
  const relativeCss = join(temp, "styles.css");
  writeFileSync(relativeCss, localFile("styles.css") + "\n.brand-mark { background-image: url(drill.svg); }\n");
  checkFallback(await renderRelease(undefined, relativeCss));
  for (const release of [
    undefined,
    null,
    { assets: [{ name: "Drill-linux-arm64.deb" }] },
    { tag_name: "..", assets: [{ name: "Drill-linux-arm64.deb" }] },
    { tag_name: "test", assets: unknown.map(name => ({ name })) },
  ]) {
    checkFallback(await renderRelease(release));
  }
} finally {
  rmSync(temp, { recursive: true, force: true });
}
