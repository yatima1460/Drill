import assert from "node:assert/strict";
import { globSync, readFileSync, statSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { setImmediate } from "node:timers/promises";
import { runInNewContext } from "node:vm";
import { parse, walk } from "css-tree";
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

for (const page of globSync("**/*.html", { cwd: site })) {
  checkLinks(parseHTML(localFile(page)).document, page);
}
for (const file of globSync("**/*.css", { cwd: site })) {
  walk(parse(localFile(file)), {
    visit: "Url",
    enter(node) { checkLocal(node.value, file); },
  });
}

// Exercise the real release script on the static page without contacting GitHub.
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
  "macos-x86-64": [".dmg", "macOS Intel"],
  "macos-arm64": [".dmg", "macOS Apple silicon"],
  "windows-x86-64": [".zip", "Windows x86-64"],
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

function checkFallback(document) {
  const fallback = document.querySelector("#release-fallback");
  assert.equal(fallback.hidden, false);
  assert.ok(fallback.querySelector(`a[href="${releases}/latest"]`));
  assert.equal(document.querySelector("#download-table").hidden, true);
  assert.equal(document.querySelectorAll("#download-table a").length, 0);
  checkAur(document, fallback);
}

checkFallback(parseHTML(localFile("index.html")).document);

async function renderRelease(response, navigator = { platform: "Linux", userAgent: "Linux" }) {
  const { document } = parseHTML(localFile("index.html"));
  const script = document.querySelector('script[src="releases.js"]');
  assert.ok(script, "index.html must load releases.js");
  let requested;
  runInNewContext(localFile(script.getAttribute("src")), {
    document,
    navigator,
    fetch: async url => {
      requested = url;
      return response();
    },
  });
  await setImmediate();
  assert.equal(requested, "https://api.github.com/repos/yatima1460/Drill/releases/latest");
  assert.equal(document.querySelector(".release-feed a").getAttribute("href"), releases + ".atom");
  assert.equal(document.querySelector("#release-date a").getAttribute("href"), releases + "/latest");
  checkLinks(document, "index.html");
  return document;
}

for (const [expected, navigator, currentOs] of [
  [olderRelease, { platform: "MacIntel", userAgent: "Mac OS" }, "macos"],
  [fullRelease, { platform: "Linux", userAgent: "Linux" }, "linux"],
  [partialRelease, { platform: "Linux", userAgent: "Linux; Android" }, undefined],
]) {
  const assets = [...Object.values(expected).flat().reverse(), ...unknown].map(name => ({ name }));
  // Duplicate and malformed asset entries should not produce extra links.
  assets.push(assets[0], null, {});
  const release = { tag_name: "test/v1", published_at: "2026-11-27T13:35:51Z", assets };
  const document = await renderRelease(() => ({ ok: true, json: async () => release }), navigator);
  const table = document.querySelector("#download-table");
  assert.equal(table.hidden, false);
  assert.equal(document.querySelector("#release-fallback").hidden, true);
  assert.equal(document.querySelector("#release-date time").getAttribute("datetime"), "2026-11-27T13:35:51.000Z");
  assert.deepEqual(Array.from(table.querySelectorAll('th[scope="col"]'), th => th.textContent), ["Platform", "x86-64", "ARM64", "Packages"]);
  const rows = table.querySelectorAll("tbody tr");
  assert.deepEqual(Array.from(rows, row => row.children.length), [4, 4, 4]);
  const packageCell = table.querySelector('[data-os="linux"] td:last-child');
  checkAur(document, packageCell);
  assert.match(table.querySelector('[data-os="macos"] th').textContent, /macOS 13 or later/);
  assert.equal(table.querySelector(".download-current-row")?.getAttribute("data-os"), currentOs);
  const actualCells = table.querySelectorAll("td .download-cell:not(#linux-packages)");
  assert.deepEqual(Array.from(actualCells, cell => cell.id), cells);
  for (const cell of actualCells) {
    const links = Array.from(cell.querySelectorAll("a"));
    assert.deepEqual(links.map(link => link.getAttribute("href")), (expected[cell.id] ?? []).map(name => `${releases}/download/test%2Fv1/${name}`), cell.id);
    if (!links.length) assert.equal(cell.textContent, "Unavailable", cell.id);
    if (links.length && extensionLabels[cell.id]) {
      const [extension, platform] = extensionLabels[cell.id];
      assert.equal(links[0].textContent, extension);
      assert.equal(links[0].getAttribute("aria-label"), `Download ${platform} ${extension} (opens in a new tab)`);
    }
  }
}

for (const response of [
  () => ({ ok: false }),
  () => { throw new Error("Offline"); },
  () => ({ ok: true, json: async () => ({ assets: [{ name: "Drill-linux-arm64.deb" }] }) }),
  () => ({ ok: true, json: async () => ({ tag_name: "test", assets: unknown.map(name => ({ name })) }) }),
]) {
  checkFallback(await renderRelease(response));
}
