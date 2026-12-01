(function () {
  const repo = "yatima1460/Drill";
  const downloadTable = document.getElementById("download-table");
  const fallback = document.getElementById("release-fallback");
  const releaseDateNode = document.getElementById("release-date");
  if (!downloadTable) return;

  const detectCurrentOs = () => {
    const platform = String(navigator.platform || "").toLowerCase();
    const ua = String(navigator.userAgent || "").toLowerCase();
    if (/android|iphone|ipad|ipod/.test(ua) || (platform === "macintel" && navigator.maxTouchPoints > 1)) return "";
    if (platform.includes("win") || ua.includes("windows")) return "windows";
    if (platform.includes("mac") || ua.includes("mac os")) return "macos";
    if (platform.includes("linux") || ua.includes("linux")) return "linux";
    return "";
  };
  const currentOs = detectCurrentOs();

  // Other assets stay on the release page. List each supported installer by its exact filename.
  const packages = [
    ["Drill-macos-x86_64.dmg", "macos-x86-64", ".dmg", "macOS Intel .dmg"],
    ["Drill-macos-arm64.dmg", "macos-arm64", ".dmg", "macOS Apple silicon .dmg"],
    ["Drill-windows-x86_64.zip", "windows-x86-64", ".zip", "Windows x86-64 .zip"],
    ["Drill-linux-amd64.deb", "linux-x86-64", ".deb", "Linux x86-64 .deb", "debian-logo.svg"],
    ["Drill-linux-x86_64.AppImage", "linux-x86-64", "AppImage", "Linux x86-64 AppImage", "appimage-logo.svg"],
    ["Drill-linux-x86_64.pkg.tar.zst", "linux-x86-64", ".pkg", "Linux x86-64 .pkg", "arch-linux-logo.svg"],
    ["Drill-linux-arm64.deb", "linux-arm64", ".deb", "Linux ARM64 .deb", "debian-logo.svg"],
    ["Drill-linux-aarch64.AppImage", "linux-arm64", "AppImage", "Linux ARM64 AppImage", "appimage-logo.svg"],
    ["Drill-linux-aarch64.pkg.tar.zst", "linux-arm64", ".pkg", "Linux ARM64 .pkg", "arch-linux-logo.svg"],
  ];

  function createButton(label, href, description, icon) {
    const link = document.createElement("a");
    link.className = "btn btn-primary";
    link.href = href;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    link.setAttribute("aria-label", "Download " + description + " (opens in a new tab)");
    if (icon) {
      link.classList.add("btn-with-icon");
      const image = document.createElement("img");
      image.className = "os-icon-img";
      image.src = icon;
      image.alt = "";
      link.append(image);
    }
    link.append(document.createTextNode(label));
    return link;
  }

  const formatRelativeAge = (fromDate, toDate) => {
    const ms = Math.max(0, toDate.getTime() - fromDate.getTime());
    const dayMs = 24 * 60 * 60 * 1000;
    const days = Math.floor(ms / dayMs);
    if (days < 1) {
      const hourMs = 60 * 60 * 1000;
      if (ms < hourMs) return "less than an hour ago";
      const hours = Math.floor(ms / hourMs);
      return hours === 1 ? "1 hour ago" : hours + " hours ago";
    }
    if (days < 30) return days === 1 ? "1 day ago" : days + " days ago";
    if (days < 365) {
      const months = Math.floor(days / 30);
      return months === 1 ? "1 month ago" : months + " months ago";
    }
    const years = Math.floor(days / 365);
    return years === 1 ? "1 year ago" : years + " years ago";
  };

  function renderRelease(release) {
    const date = new Date(release.published_at || release.created_at || "");
    const title = release.name || release.tag_name;
    if (title && Number.isFinite(date.getTime())) {
      const latest = document.createElement("a");
      latest.href = "https://github.com/" + repo + "/releases/latest";
      latest.textContent = String(title);
      const time = document.createElement("time");
      time.dateTime = date.toISOString();
      time.textContent = date.toLocaleDateString(undefined, {
        year: "numeric", month: "short", day: "numeric",
      });
      releaseDateNode.replaceChildren("Latest release: ", latest, " · ", time,
        " (" + formatRelativeAge(date, new Date()) + ")");
    }

    const tag = release.tag_name;
    if (typeof tag !== "string" || !tag || tag === "." || tag === ".." || !Array.isArray(release.assets)) return;

    const available = new Set(release.assets.map(asset => asset?.name));
    const downloads = packages.filter(([name]) => available.has(name));
    if (!downloads.length) return;

    for (const [name, cellId, label, description, icon] of downloads) {
      const cell = document.getElementById(cellId);
      if (!cell.childElementCount) cell.textContent = "";
      const href = "https://github.com/" + repo + "/releases/download/" +
        encodeURIComponent(tag) + "/" + encodeURIComponent(name);
      cell.append(createButton(label, href, description, icon));
    }

    const currentRow = downloadTable.querySelector('[data-os="' + currentOs + '"]');
    if (currentRow) {
      const hint = document.createElement("small");
      hint.className = "download-note download-current-os";
      hint.textContent = "Your OS";
      currentRow.querySelector('th[scope="row"]').append(hint);
      currentRow.classList.add("download-current-row");
    }
    document.getElementById("linux-packages").append(document.getElementById("aur-download"));
    downloadTable.hidden = false;
    fallback.hidden = true;
  }

  fetch("https://api.github.com/repos/" + repo + "/releases/latest", { credentials: "omit" })
    .then((response) => {
      if (!response.ok) throw new Error("Release details unavailable");
      return response.json();
    })
    .then(renderRelease)
    .catch(() => {
      // The static release, AUR and feed links work without GitHub API access.
    });
})();
