(() => {
  function currentPlatform() {
    const { userAgent = "", platform = "", maxTouchPoints = 0 } = navigator;
    if (/iPhone|iPad|iPod/i.test(userAgent)) return "ios";
    // iPadOS can request desktop sites with a macOS user agent.
    if (platform === "MacIntel" && maxTouchPoints > 1) return "ios";
    if (/Android/i.test(userAgent)) return "android";
    if (/CrOS/i.test(userAgent)) return null;
    const system = navigator.userAgentData?.platform || platform || userAgent;
    if (/Mac/i.test(system)) return "macos";
    if (/Win/i.test(system)) return "windows";
    if (/Linux/i.test(system)) return "linux";
    return null;
  }

  const featured = document.querySelector(".download-featured");
  const platform = currentPlatform();
  const selected = platform
    ? document.querySelector(`[data-download-platform="${platform}"]`)
    : null;
  if (featured && selected) {
    const heading = selected.querySelector("h3");
    heading.textContent = heading.dataset.featuredTitle;
    featured.append(selected);
    featured.hidden = false;
  }

  const releaseOrigin =
    window.location?.origin === "https://reboot.getsituate.com"
      ? "https://reboot.getsituate.com"
      : "https://getsituate.com";

  function fetchMetadata(path) {
    return fetch(path, {
      cache: "no-store",
      credentials: "omit",
      redirect: "error",
      referrerPolicy: "no-referrer",
      signal: AbortSignal.timeout(10000),
    });
  }

  function setUpWindowsDownload() {
    const dialog = document.querySelector("#windows-download-dialog");
    if (typeof dialog?.showModal !== "function") return;

    const actions = document.querySelector(".windows-download-actions");
    const buttons = [
      ...actions.querySelectorAll("[data-windows-architecture]"),
    ];
    const status = document.getElementById("windows-availability");
    const recommendation = document.getElementById(
      "windows-download-recommendation",
    );
    const title = document.getElementById("windows-installer-title");
    const confirm = dialog.querySelector("[data-download-confirm]");
    let release;
    let opener;
    let refreshId = 0;

    async function recommendArchitecture() {
      if (platform !== "windows") return;
      try {
        const hints = await navigator.userAgentData?.getHighEntropyValues([
          "architecture",
          "bitness",
          "wow64",
        ]);
        if (hints?.bitness !== "64" || hints.wow64) return;
        const recommended = buttons.find(
          ({ dataset }) =>
            (dataset.windowsArchitecture === "x64" &&
              hints.architecture === "x86") ||
            (dataset.windowsArchitecture === "arm64" &&
              hints.architecture === "arm"),
        );
        if (!recommended) return;
        recommended.classList.add("is-recommended");
        recommended.setAttribute("aria-describedby", recommendation.id);
        if (!dialog.open && !actions.contains(document.activeElement))
          actions.prepend(recommended);
      } catch {
        // Architecture hints are optional; leave both choices equally prominent.
      }
    }

    for (const button of buttons) {
      button.addEventListener("click", () => {
        const architecture = button.dataset.windowsArchitecture;
        const url = release?.installers.get(architecture);
        if (!url || dialog.open) return;
        title.textContent = title.dataset.title.replace(
          "{architecture}",
          architecture === "arm64" ? "ARM64" : "x64",
        );
        confirm.href = url;
        opener = button;
        dialog.showModal();
      });
    }
    dialog
      .querySelector("[data-download-cancel]")
      .addEventListener("click", () => dialog.close());
    confirm.addEventListener("click", (event) => {
      if (!dialog.open || !release) {
        event.preventDefault();
        return;
      }
      dialog.close();
      void window.situateAnalytics?.capture("download_clicked", {
        platform: "windows",
        version: release.version,
      });
    });
    dialog.addEventListener("close", () => {
      if (dialog.open) return;
      confirm.removeAttribute("href");
      opener?.focus({ preventScroll: true });
      opener = undefined;
    });

    async function refreshWindows() {
      const requestId = ++refreshId;
      if (dialog.open) dialog.close();
      confirm.removeAttribute("href");
      release = undefined;
      for (const button of buttons) button.disabled = true;
      status.textContent = status.dataset.unavailable;
      try {
        const response = await fetchMetadata(
          "/releases/windows/current/download.json",
        );
        if (!response.ok) return;
        const descriptor = await response.json();
        const version = descriptor?.version;
        if (
          requestId !== refreshId ||
          descriptor?.distribution !== "direct" ||
          typeof version !== "string" ||
          !/^(?:0|[1-9]\d{0,4})\.(?:0|[1-9]\d{0,4})\.(?:0|[1-9]\d{0,4})$/.test(
            version,
          ) ||
          version !== version.trim() ||
          version.split(".").some((part) => Number(part) > 65535)
        )
          return;
        const installers = new Map();
        for (const architecture of ["x64", "arm64"]) {
          const entry = descriptor.installers?.[architecture];
          const url = `${releaseOrigin}/releases/${version}/Situate-${version}-windows-${architecture}-setup.exe`;
          if (
            entry?.url !== url ||
            !Number.isSafeInteger(entry.size) ||
            entry.size <= 0 ||
            typeof entry.sha256 !== "string" ||
            entry.sha256.length !== 64 ||
            !/^[a-f0-9]{64}$/.test(entry.sha256)
          )
            return;
          installers.set(architecture, url);
        }
        release = { version, installers };
        status.textContent = status.dataset.available.replace(
          "{version}",
          version,
        );
        for (const button of buttons) button.disabled = false;
      } catch {
        // An unavailable feed must not leave a stale or unverified download link.
      }
    }

    void recommendArchitecture();
    void refreshWindows();
    window.addEventListener("pageshow", (event) => {
      if (event.persisted) void refreshWindows();
    });
  }

  setUpWindowsDownload();

  const link = document.querySelector('[data-platform="macos"]');
  const status = document.getElementById("macos-availability");
  if (!link || !status) return;

  function validRelease(release) {
    if (!release || typeof release !== "object") return false;
    const version = release.version;
    const semver =
      typeof version === "string" &&
      /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/.exec(
        version,
      );
    if (
      !semver ||
      version !== version.trim() ||
      semver[1]?.split(".").some((part) => /^0\d+$/.test(part)) ||
      release.distribution !== "direct" ||
      !["universal", "aarch64", "x86_64"].includes(release.architecture) ||
      typeof release.minimumSystemVersion !== "string" ||
      !/^\d{1,3}\.\d{1,3}(?:\.\d{1,3})?$/.test(release.minimumSystemVersion) ||
      release.minimumSystemVersion !== release.minimumSystemVersion.trim() ||
      typeof release.sha256 !== "string" ||
      release.sha256.length !== 64 ||
      !/^[a-fA-F0-9]{64}$/.test(release.sha256) ||
      !Number.isSafeInteger(release.size) ||
      release.size <= 0 ||
      typeof release.url !== "string"
    )
      return false;
    const prefix = `${releaseOrigin}/releases/${version}/`;
    return (
      new URL(release.url).href === release.url &&
      release.url.startsWith(prefix) &&
      /^[A-Za-z0-9][A-Za-z0-9._+-]*\.dmg$/.test(
        release.url.slice(prefix.length),
      )
    );
  }

  let availableVersion;
  link.addEventListener("click", () => {
    if (availableVersion)
      void window.situateAnalytics?.capture("download_clicked", {
        platform: "macos",
        version: availableVersion,
      });
  });

  async function refresh() {
    availableVersion = undefined;
    link.removeAttribute("href");
    link.setAttribute("aria-disabled", "true");
    link.setAttribute("tabindex", "-1");
    status.textContent = status.dataset.unavailable;
    try {
      const response = await fetchMetadata("/releases/current/download.json");
      if (!response.ok) return;
      const release = await response.json();
      if (!validRelease(release)) return;
      const architecture = status.dataset[release.architecture];
      status.textContent = status.dataset.available.replace(
        /\{(version|minimumSystemVersion|architecture)\}/g,
        (_, key) => (key === "architecture" ? architecture : release[key]),
      );
      availableVersion = release.version;
      link.href = release.url;
      link.removeAttribute("aria-disabled");
      link.removeAttribute("tabindex");
    } catch {
      // Leave the download unavailable when metadata cannot be validated.
    }
  }

  void refresh();
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) void refresh();
  });
})();
