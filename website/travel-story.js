(() => {
  const story = document.querySelector("#story");
  if (
    !story ||
    !window.IntersectionObserver ||
    !window.ResizeObserver ||
    !CSS.supports("container-type: size") ||
    !CSS.supports("width: min(1cqw, 1cqh, 1svh)")
  )
    return;
  const motion = matchMedia(
    "screen and (prefers-reduced-motion: no-preference) and (min-height: 560px) and (min-width: 320px)",
  );
  const stage = story.querySelector(".story-stage");
  if (getComputedStyle(stage).position !== "sticky") return;
  const art = stage.querySelector(".story-art");
  const originals = stage.querySelector(".story-originals");
  const zoom = originals.querySelector("svg");
  zoom.remove();
  const notice = stage.querySelector(".story-notice");
  const sources = [...story.querySelectorAll(".screen-link")];
  const header = document.querySelector(".header");
  const viewer = document.querySelector(".screen-viewer");
  const links = sources.map((source) => {
    const link = source.cloneNode(false);
    link.removeAttribute("class");
    link.append(zoom.cloneNode(true), source.dataset.open);
    link.setAttribute("aria-description", source.querySelector("img").alt);
    originals.append(link);
    return link;
  });
  const image = (index, name) => {
    const copy = sources[index].querySelector("img").cloneNode();
    copy.className = name;
    copy.addEventListener("load", queue);
    copy.addEventListener("error", () => {
      failed = true;
      updateMode();
    });
    art.append(copy);
    return copy;
  };
  let failed = false;
  const inbox = image(0, "mail-in");
  const draft = image(2, "mail-out");
  const app = stage.querySelector(".story-app");
  const typed = app.querySelector(".story-typed");
  const rest = app.querySelector(".story-rest");
  const message = story
    .querySelector("blockquote")
    .textContent.trim()
    .replace(/^“|”$/g, "");
  const tasks = app.querySelector(".story-jobs");
  const status = tasks.querySelector(".story-state");
  const workingLabel = status.textContent;
  const jobs = [...tasks.querySelectorAll(".story-job")];
  const throughSheet =
    jobs.findIndex((job) => job.hasAttribute("data-sheet")) + 1;
  const reply = app.querySelector(".story-reply");
  let wordCount = 0;
  const lines = [...reply.children].map((element) => {
    const words = element.textContent.trim().split(" ");
    const start = wordCount;
    wordCount += words.length;
    return { element, words, start };
  });

  // Keep the full request in the composer so typing does not move the window.
  rest.textContent = message;
  let revealed = -1;
  function conversation(composing, working, streaming) {
    const letters = Math.round(message.length * clamp(composing / 0.62));
    if (typed.textContent.length !== letters) {
      typed.textContent = message.slice(0, letters);
      rest.textContent = message.slice(letters);
    }
    const sent = ease(clamp((composing - 0.72) / 0.24));
    app.style.setProperty("--sent", sent);
    if (tasks.hidden !== sent < 1) tasks.hidden = sent < 1;
    const label =
      working >= jobs.length ? status.dataset.complete : workingLabel;
    if (status.textContent !== label) status.textContent = label;
    jobs.forEach((job, i) => {
      const show = ease(clamp((working - i - 0.25) * 2));
      if (job.hidden !== (show === 0)) job.hidden = show === 0;
      job.style.opacity = show;
      job.style.transform = `translateY(${(1 - show) * 8}px)`;
    });
    const count = Math.round(wordCount * clamp(streaming / 0.65));
    if (count === revealed) return;
    revealed = count;
    reply.hidden = count === 0;
    for (const { element, words, start } of lines) {
      const size = Math.max(0, Math.min(words.length, count - start));
      const text = words.slice(0, size).join(" ");
      if (element.textContent !== text) element.textContent = text;
      element.classList.toggle("writing", size > 0 && size < words.length);
    }
  }

  const anchors = [
    ".story-request",
    ".story-work h3",
    ".trip-scroll",
    ".story-work p:last-child",
    ".story-row:last-child",
  ].map((selector) => story.querySelector(selector));
  const clamp = (n) => Math.min(1, Math.max(0, n));
  const ease = (n) => n * n * (3 - 2 * n);
  let frame = 0;
  let visible = false;
  let stops;
  function measure() {
    // Each cue passes the middle of the visible text column, below the stage on phones.
    const inset = parseFloat(getComputedStyle(stage).top);
    const stacked = getComputedStyle(story).display !== "grid";
    const above = stacked ? inset + stage.offsetHeight : inset;
    const space = stacked ? innerHeight - above : stage.offsetHeight;
    const line = above + space / 2;
    const top = story.getBoundingClientRect().top;
    stops = anchors.map((el) => {
      const rect = el.getBoundingClientRect();
      const cue = Math.min(rect.height / 2, space * 0.42);
      return rect.top - top + cue - line + header.offsetHeight;
    });
  }
  function draw() {
    frame = 0;
    if (stage.hidden || document.hidden || viewer.open) return;
    if (!stops) measure();
    const y =
      header.getBoundingClientRect().bottom - story.getBoundingClientRect().top;
    const part = (start, end) => clamp((y - start) / (end - start));
    const [request, work, table, receipts, end] = stops;
    const opening = part(0, request);
    const enter = ease(part(-innerHeight * 0.62, -innerHeight * 0.2));
    const opened = inbox.naturalWidth
      ? ease(clamp((opening - 0.08) / 0.38))
      : 0;
    const front = ease(clamp((opening - 0.7) / 0.3));
    const composing = part(request, work);
    const working =
      throughSheet * part(work, table) +
      (jobs.length - throughSheet) * part(table, receipts);
    const streaming = part(receipts, end);
    const saved = draft.naturalWidth
      ? ease(clamp((streaming - 0.74) / 0.2))
      : 0;
    notice.style.transform = `translate(${(1 - enter) * 18}%,${(enter - 1) * 35 - opened * 55}%) scale(${0.92 + enter * 0.08})`;
    notice.style.opacity = enter * (1 - clamp(opened * 5 + front));
    inbox.style.opacity = clamp(opened * 8) * (1 - front * 0.26) * (1 - saved);
    inbox.style.transform = `translate(calc((45% - 47cqw) * ${front}), calc((45% - 46cqh) * ${front})) scale(${0.58 + 0.42 * opened - 0.1 * front})`;
    app.style.opacity = clamp(front * 5) * (1 - saved * 0.55);
    app.style.transform = `translate(${(1 - front) * 10 - saved * 11}%,${(1 - front) * 15 - saved * 13}%) scale(${0.77 + 0.23 * front - 0.06 * saved})`;
    conversation(composing, working, streaming);
    draft.style.opacity = clamp(saved * 5);
    draft.style.transform = `translate(${(1 - saved) * 9}%,${(1 - saved) * 14}%) scale(${0.82 + 0.18 * saved})`;
    const current = saved > 0.5 ? 2 : front > 0.5 ? 1 : 0;
    links.forEach((link, i) => link.classList.toggle("current", current === i));
  }
  function queue() {
    if (!frame && visible && !stage.hidden && !document.hidden)
      frame = requestAnimationFrame(draw);
  }
  function resize() {
    stops = null;
    queue();
  }
  function updateMode() {
    const enabled = motion.matches && !failed;
    const focused = (enabled ? sources : links).indexOf(document.activeElement);
    stage.hidden = !enabled;
    story.classList.toggle("flowing", enabled);
    if (focused !== -1) (enabled ? links : sources)[focused].focus();
    resize();
  }
  const layout = new ResizeObserver(resize);
  for (const el of [story, stage, header, ...anchors]) layout.observe(el);
  const observer = new IntersectionObserver(
    ([entry]) => {
      visible = entry.isIntersecting;
      queue();
    },
    { rootMargin: "200px" },
  );
  observer.observe(story);
  addEventListener("scroll", queue, { passive: true });
  addEventListener("resize", resize);
  addEventListener("pageshow", resize);
  document.addEventListener("visibilitychange", queue);
  viewer.addEventListener("close", queue);
  motion.addEventListener("change", updateMode);
  updateMode();
})();
