(() => {
  const reel = document.querySelector(".hero-reel");
  const motion = matchMedia(
    "screen and (prefers-reduced-motion: no-preference)",
  );
  if (
    !reel ||
    !motion.matches ||
    !window.IntersectionObserver ||
    !window.ResizeObserver ||
    !window.SituateBend ||
    !window.SituateBendPerformance ||
    !CSS.supports("container-type: inline-size") ||
    getComputedStyle(reel).containerType !== "inline-size"
  )
    return;

  const find = (name) => reel.querySelector(".reel-" + name);
  const scene = find("scene");
  const app = find("window");
  const controls = find("controls");
  const pause = find("pause");
  const skip = find("skip");
  const replay = find("replay");
  const actor = find("actor");
  const bend = find("bend");
  const thinker = find("thinker");
  const fallback = actor.innerHTML;
  let rig;
  try {
    actor.innerHTML = window.SituateBend.render({
      idPrefix: "website-hero",
      pose: "rest",
      expression: "welcome",
      decorative: true,
    });
    rig = window.SituateBendPerformance.create(actor.querySelector("svg"));
  } catch {
    actor.innerHTML = fallback;
    return;
  }

  const prompts = [...reel.querySelectorAll(".reel-message")].map((message) => {
    const [typed, rest] = message.querySelectorAll("span");
    return { typed, rest, text: rest.textContent };
  });
  const reply = [...find("response").children];
  const jobs = [...find("work").children];
  const again = find("again");
  const idea = find("idea");
  const morning = find("morning");
  const sun = find("sun");
  const cursor = find("cursor");
  const duration = 15.9;
  let elapsed = 0;
  let previous = 0;
  let frame = 0;
  let visible = false;
  let paused = false;

  function type({ typed, rest, text }, progress) {
    const length = Math.round(progress * text.length);
    if (typed.textContent.length !== length) {
      typed.textContent = text.slice(0, length);
      rest.textContent = text.slice(length);
    }
  }

  function draw(t) {
    const ease = (from, to) => {
      const p = Math.min(1, Math.max(0, (t - from) / (to - from)));
      return p * p * (3 - 2 * p);
    };
    const hold = (start, inAt, outAt, end) =>
      ease(start, inAt) - ease(outAt, end);
    const pulse = (at, half) => hold(at - half, at, at, at + half);
    const phase =
      t < 7.1 ? "chat" : t < 12.1 ? "build" : t < 14.35 ? "morning" : "agenda";
    if (reel.dataset.scene !== phase) reel.dataset.scene = phase;
    const set = (key, n) => reel.style.setProperty("--" + key, n.toFixed(4));
    const build = phase === "build";
    if (phase === "chat" || build) {
      const lines = build ? jobs : reply;
      type(
        prompts[build ? 1 : 0],
        build ? ease(7.39, 8.73) : 0.55 + 0.45 * ease(0.05, 0.6),
      );
      set("sent", build ? ease(8.9, 9.2) : ease(0.69, 0.97));
      lines.forEach((line, i) => {
        const start = build ? 9.23 + i * 0.35 : 1.02 + i * 0.23;
        const p = ease(start, start + 0.2);
        line.style.opacity = p;
        line.style.transform = `translateY(${(1 - p) * 0.45}em)`;
      });
    }

    const reflect = hold(3.86, 4.22, 7.22, 7.57);
    const thought = hold(4, 4.24, 5.48, 5.78);
    const spark = pulse(5.83, 0.41);
    set("reflect", reflect);
    set("bubble", hold(3.98, 4.27, 6.98, 7.21));
    again.style.opacity = 1 - ease(5.23, 5.4);
    idea.style.opacity = ease(5.41, 5.66);
    set("sketch", ease(5.74, 6.12));
    set("spark", spark + pulse(11.57, 0.49));
    bend.classList.toggle(
      "thinking",
      t > 4.06 && t < 5.55 && thinker.naturalWidth > 0,
    );
    bend.style.setProperty("--tilt", -5 * thought + 3 * spark + "deg");

    // Look toward Files before the camera moves. Keep the pointer in the
    // coordinates of the new row so the click lands there at either scale.
    const look = hold(10.23, 10.58, 14.48, 15.2);
    set("drawer", hold(10.48, 10.98, 14.49, 15.1));
    set("zoom", hold(10.59, 11.22, 14.46, 15.16));
    set("installed", ease(11.07, 11.37));
    morning.style.opacity = hold(12.1, 12.34, 13.43, 13.71);
    sun.style.transform = "scaleY(" + ease(12.08, 12.67) + ")";
    set("hover", ease(13.96, 14.2));
    const travel = 1 - ease(13.56, 14.22);
    cursor.style.opacity = hold(13.5, 13.76, 14.46, 14.87);
    cursor.style.transform = `translate(${travel * 520}%,${travel * 290}%) scale(${1 - 0.24 * pulse(14.34, 0.12)})`;

    const read = hold(0.55, 1.38, 3.56, 3.88);
    const present = hold(14.98, 15.36, 15.46, 15.9);
    rig.set({
      gazeX:
        0.95 -
        0.7 * ease(1.47, 2) +
        0.72 * ease(2, 2.4) -
        look -
        0.9 * ease(15.1, 15.8),
      gazeY:
        -0.95 +
        0.65 * ease(1.4, 2.62) -
        0.55 * reflect -
        0.7 * look +
        0.3 * ease(15.12, 15.8),
      blink:
        pulse(2.93, 0.11) +
        pulse(4.06, 0.12) +
        pulse(5.55, 0.12) +
        pulse(9.24, 0.12) +
        pulse(13.15, 0.12) +
        pulse(15.65, 0.12),
      mouth: 0.8 * spark,
      bob: 4 * thought - 8 * spark - 4 * present,
      lean:
        5 * read + 3 * hold(7.52, 8.46, 10.2, 10.58) - 4 * look - 2 * present,
      present: present + 0.24 * ease(15.46, 15.9),
    });
  }

  function finish() {
    cancelAnimationFrame(frame);
    frame = previous = 0;
    elapsed = duration;
    delete reel.dataset.scene;
    bend.classList.remove("thinking");
    rig.set({ present: 0.24 });
    replay.hidden = false;
    if (controls.contains(document.activeElement))
      replay.focus({ preventScroll: true });
    pause.hidden = skip.hidden = true;
  }

  function stop() {
    finish();
    intersection?.disconnect();
    window.removeEventListener("resize", fit);
    resize.disconnect();
    overlays.disconnect();
    document.removeEventListener("visibilitychange", sync);
    motion.removeEventListener("change", stop);
    if (controls.contains(document.activeElement))
      scene.focus({ preventScroll: true });
    controls.hidden = true;
  }

  function tick(time) {
    if (previous) elapsed += Math.min(0.08, (time - previous) / 1000);
    previous = time;
    if (elapsed >= duration) return finish();
    draw(elapsed);
    frame = requestAnimationFrame(tick);
  }

  const header = document.querySelector(".header");
  const panel = document.querySelector("[data-analytics-panel]");
  const overlays = new MutationObserver(sync);
  const resize = new ResizeObserver(fit);
  let intersection;
  function fit() {
    const top = header.offsetHeight;
    if (app.offsetHeight * 0.8 > innerHeight - top) return stop();
    const bottom =
      panel && !panel.hidden
        ? innerHeight - panel.getBoundingClientRect().top
        : 0;
    intersection?.disconnect();
    visible = false;
    sync();
    intersection = new IntersectionObserver(
      ([entry]) => {
        visible = entry.intersectionRatio >= 0.8;
        sync();
      },
      { threshold: 0.8, rootMargin: `-${top}px 0px -${bottom}px` },
    );
    intersection.observe(app);
  }
  function sync() {
    if (elapsed >= duration) return;
    const play =
      visible &&
      !document.hidden &&
      !paused &&
      !document.querySelector("dialog[open],.mobile-menu[open]");
    if (play && !frame) frame = requestAnimationFrame(tick);
    if (!play) {
      cancelAnimationFrame(frame);
      previous = frame = 0;
    }
  }
  function setPaused(value) {
    paused = value;
    pause.classList.toggle("is-paused", paused);
    pause.title = paused ? pause.dataset.resume : pause.dataset.pause;
    pause.setAttribute("aria-label", pause.title);
    sync();
  }
  pause.addEventListener("click", () => setPaused(!paused));
  skip.addEventListener("click", finish);
  replay.addEventListener("click", () => {
    elapsed = 0;
    draw(0);
    setPaused(false);
    pause.hidden = skip.hidden = false;
    pause.focus({ preventScroll: true });
    replay.hidden = true;
  });
  draw(0);
  controls.hidden = false;
  document.addEventListener("visibilitychange", sync);
  motion.addEventListener("change", stop);
  for (const element of document.querySelectorAll("dialog,.mobile-menu"))
    overlays.observe(element, {
      attributes: true,
      attributeFilter: ["open"],
    });
  resize.observe(app);
  resize.observe(header);
  if (panel) resize.observe(panel);
  window.addEventListener("resize", fit);
})();
