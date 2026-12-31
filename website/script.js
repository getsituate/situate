(() => {
  const root = document.documentElement;
  const viewer = document.querySelector(".screen-viewer");
  const preference = matchMedia("(prefers-reduced-motion: reduce)");
  let frame = 0;

  function updateProgress() {
    frame = 0;
    const travel = root.scrollHeight - innerHeight;
    const progress =
      travel > 0 ? Math.max(0, Math.min(1, scrollY / travel)) : 0;
    root.style.setProperty("--page-progress", progress.toFixed(5));
  }

  function requestProgress() {
    if (!frame && !document.hidden)
      frame = requestAnimationFrame(updateProgress);
  }

  function syncMotion() {
    root.classList.toggle(
      "motion-still",
      preference.matches || document.hidden || viewer.open,
    );
    requestProgress();
  }

  preference.addEventListener("change", syncMotion);
  document.addEventListener("visibilitychange", syncMotion);
  for (const event of ["scroll", "resize", "pageshow"])
    addEventListener(event, requestProgress, { passive: true });

  const canvas = viewer.querySelector(".viewer-canvas");
  const viewerImage = canvas.querySelector("img");
  const zoom = viewer.querySelector(".viewer-zoom");
  const close = viewer.querySelector(".viewer-close");
  let opener;
  let previousOverflow;
  document.addEventListener("click", (event) => {
    const link = event.target.closest("a[data-viewer]");
    if (
      !link ||
      !viewer.showModal ||
      event.defaultPrevented ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    )
      return;
    event.preventDefault();
    opener = link;
    const source =
      link.querySelector("img") ||
      document.querySelector(`img[src="${link.getAttribute("href")}"]`);
    viewerImage.src = source?.currentSrc || link.href;
    viewerImage.alt = source?.alt || link.dataset.title;
    viewer.querySelector("h2").textContent = link.dataset.title;
    canvas.classList.remove("is-zoomed");
    const imageWidth =
      source?.currentSrc !== link.href && source?.naturalWidth
        ? source.naturalWidth
        : (source?.getAttribute("width") ?? 1368);
    canvas.style.setProperty("--image-width", `${imageWidth}px`);
    canvas.scrollTo(0, 0);
    zoom.textContent = zoom.dataset.zoom;
    zoom.setAttribute("aria-pressed", "false");
    previousOverflow = root.style.overflow;
    root.style.overflow = "hidden";
    viewer.showModal();
    syncMotion();
    close.focus();
  });
  close.addEventListener("click", () => viewer.close());
  viewer.addEventListener("click", (event) => {
    if (event.target !== viewer) return;
    const rect = viewer.getBoundingClientRect();
    if (
      event.clientX < rect.left ||
      event.clientX > rect.right ||
      event.clientY < rect.top ||
      event.clientY > rect.bottom
    )
      viewer.close();
  });
  viewer.addEventListener("close", () => {
    root.style.overflow = previousOverflow || "";
    opener?.focus({ preventScroll: true });
    syncMotion();
  });
  zoom.addEventListener("click", () => {
    const enlarged = canvas.classList.toggle("is-zoomed");
    zoom.textContent = enlarged ? zoom.dataset.fit : zoom.dataset.zoom;
    zoom.setAttribute("aria-pressed", String(enlarged));
    canvas.scrollTo(0, 0);
  });

  syncMotion();
})();
