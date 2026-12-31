(() => {
  const stage = document.querySelector(".meeting-stage");
  const demo = stage.querySelector(".meeting-demo");
  const dialog = stage.querySelector("dialog");
  const find = (selector) => demo.querySelector(selector);
  const control = (name) => find(`[data-action="${name}"]`);
  const pages = new Map(
    Array.from(demo.querySelectorAll("[data-screen]"), (node) => [
      node.dataset.screen,
      node,
    ]),
  );
  const sidebar = find(".demo-sidebar");
  const hint = find(".demo-hint");
  const context = find(".demo-context");
  const compact = matchMedia("(max-width: 880px)");
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const steps = [
    "request",
    "choose",
    "done",
    "today",
    "meeting",
    "adapt",
    "changed",
  ];
  const visits = ["chat"];
  let position = 0;
  let page;
  let built = false;
  let rule;
  let work;

  const explorer = find(".demo-files");
  const tree = find(".demo-file-list");
  const search = tree.querySelector("input");
  const reader = find(".demo-reader");
  const entries = [...tree.querySelectorAll("[data-go]")];

  function filterFiles() {
    const query = search.value.trim().toLowerCase();
    for (const entry of entries) {
      const match = [entry.textContent, entry.dataset.guest].some((value) =>
        value.toLowerCase().includes(query),
      );
      entry.hidden = !match;
    }
    for (const folder of tree.querySelectorAll("details")) {
      folder.hidden = !folder.querySelector("button:not([hidden])");
      if (!folder.hidden) folder.open = true;
    }
    tree.querySelector(".file-tree p").hidden = entries.some(
      (entry) => !entry.hidden,
    );
  }
  search.addEventListener("input", filterFiles);

  function setSource(source) {
    const button = control("source");
    const label = source ? button.dataset.read : button.dataset.source;
    button.setAttribute("aria-label", label);
    button.title = label;
    button.querySelector("span").textContent = label;
    page.querySelector(".demo-document").hidden = source;
    page.querySelector(".demo-source").hidden = !source;
    page.scrollTop = 0;
  }

  function displayFiles() {
    const { screen, step, title } = page.dataset;
    const reading = step === "file";
    explorer.hidden = !reading && step !== "files";
    if (explorer.hidden) return;
    reader.hidden = !reading;
    explorer.classList.toggle("reading", reading);
    for (const entry of entries)
      entry.setAttribute("aria-current", String(entry.dataset.go === screen));
    if (!reading) {
      explorer.classList.remove("tree-closed");
      return;
    }
    const selected = tree.querySelector('[aria-current="true"]');
    if (selected.hidden) {
      search.value = "";
      filterFiles();
    }
    const folder = selected.closest("details");
    folder.open = true;
    reader.querySelector(".demo-path span").textContent = folder
      .querySelector("summary")
      .textContent.trim();
    reader.querySelector(".demo-path strong").textContent = title;
    setSource(false);
    // Keep the selected row visible without moving the surrounding web page.
    const list = tree.querySelector(".file-tree");
    const row = selected.getBoundingClientRect();
    const bounds = list.getBoundingClientRect();
    if (row.top < bounds.top) list.scrollTop += row.top - bounds.top;
    if (row.bottom > bounds.bottom)
      list.scrollTop += row.bottom - bounds.bottom;
  }

  const actions = find(".demo-actions");
  const toggles = [
    control("actions"),
    control("options"),
    control("mobileActions"),
  ];
  let opener;
  function showActions(button) {
    opener?.setAttribute("aria-expanded", "false");
    actions.hidden = !button;
    opener = button;
    if (button) {
      button.setAttribute("aria-expanded", "true");
      actions.classList.toggle(
        "context-actions",
        button === control("options"),
      );
      actions.querySelector("button").focus({ preventScroll: true });
    }
  }
  for (const toggle of toggles) {
    toggle.setAttribute("aria-controls", actions.id);
    toggle.setAttribute("aria-expanded", "false");
  }
  for (const type of ["pointerdown", "focusin"]) {
    document.addEventListener(type, ({ target }) => {
      // In WebKit a pointer press can focus the dialog before the button receives its click.
      if (target === dialog && type === "focusin") return;
      if (opener && !opener.contains(target) && !actions.contains(target))
        showActions();
    });
  }

  const shell = find(".demo-shell");
  const guide = find(".demo-guide");
  const panel = find(".guide-panel");
  const ring = find(".guide-target");
  let tipTimer;
  let highlighted;
  let dismissed = false;

  function tipTarget() {
    const { step } = page.dataset;
    const drawer = demo.classList.contains("menu-open");
    const agenda = sidebar.querySelector('[data-go="today"]');
    const changed = step === "changed";
    if (drawer || step === "done" || changed) {
      if (!built)
        return ["conversation", sidebar.querySelector('[data-go="chat"]')];
      if (!sidebar.offsetWidth)
        return [changed ? "reopen" : "drawer", control("menu")];
      return [changed ? "changed" : "done", agenda];
    }
    switch (step) {
      case "request":
        return [step, page.querySelector(".demo-send")];
      case "choose":
      case "adapt":
        return [step, page.querySelector(".question-options")];
      case "today":
        return [rule || step, page.querySelector(".day-event")];
      case "meeting": {
        const links = [...page.querySelectorAll(".demo-link")];
        const area = page.querySelector(".demo-guests").getBoundingClientRect();
        const link = links.find((node) => {
          const rect = node.getBoundingClientRect();
          return rect.top >= area.top && rect.bottom <= area.bottom;
        });
        if (link && !reviewed()) return [step, link];
        return ["reviewed", page.querySelector(".demo-adapt")];
      }
      case "files":
        return [step, search];
      case "file":
        if (pages.get(visits[position - 1])?.dataset.step === "meeting")
          return [step, control("back")];
        return ["browse", control("source")];
      case "views":
      case "plugins":
        if (!built)
          return ["conversation", page.querySelector('[data-go="chat"]')];
        return step === "views"
          ? ["done", page.querySelector('[data-go="today"]')]
          : ["reviewed", page.querySelector(".demo-adapt")];
    }
  }

  function hideTip() {
    clearTimeout(tipTimer);
    if (guide.hidden) return;
    guide.hidden = true;
    hint.querySelector(".sr-only").textContent = "";
    if (highlighted) {
      if (highlighted.describedBy)
        highlighted.target.setAttribute(
          "aria-describedby",
          highlighted.describedBy,
        );
      else highlighted.target.removeAttribute("aria-describedby");
      highlighted = null;
    }
  }

  function showTip(key, target) {
    hideTip();
    if (work || opener || document.hidden || !target?.offsetWidth) return;
    const rect = target.getBoundingClientRect();
    const box = shell.getBoundingClientRect();
    const top = Math.max(
      box.top,
      dialog.open
        ? 0
        : document.querySelector(".header").getBoundingClientRect().bottom,
    );
    const bottom = Math.min(box.bottom, innerHeight);
    const center = document.elementFromPoint(
      rect.x + rect.width / 2,
      rect.y + rect.height / 2,
    );
    if (!target.contains(center) || rect.bottom > bottom || rect.top < top)
      return;
    for (const tip of panel.querySelectorAll("[data-tip]"))
      tip.hidden = tip.dataset.tip !== key;
    guide.hidden = false;
    const { width, height } = panel.getBoundingClientRect();
    const xMin = box.left + 12;
    const xMax = box.right - 12 - width;
    // Keep the prepared message readable while pointing at its send button.
    const avoid =
      target
        .closest(".demo-composer, .question-prompt")
        ?.getBoundingClientRect() ?? rect;
    const above = avoid.top - height - 8;
    const agenda = target.closest(".day-list")?.getBoundingClientRect();
    const beside = rect.left - 18 - width;
    const after = rect.right + 18;
    let x = Math.min(
      xMax,
      Math.max(xMin, rect.left + (rect.width - width) / 2),
    );
    let y;
    if (agenda && agenda.bottom + height + 24 <= bottom) y = agenda.bottom + 14;
    else if (agenda && rect.top - height - 16 >= top)
      y = rect.top - height - 10;
    else if (key === "request" && above >= top + 2) y = above;
    else if (key === "meeting" && rect.bottom + height + 72 <= bottom)
      y = rect.bottom + 64;
    else if (
      above >= top + 4 &&
      (key === "choose" || key === "adapt") &&
      beside < xMin
    )
      y = above;
    else if (beside >= xMin || after <= xMax) {
      x = beside >= xMin ? beside : after;
      y = Math.max(
        top + 10,
        Math.min(bottom - height - 10, rect.top + (rect.height - height) / 2),
      );
    } else if (rect.bottom + 18 + height <= bottom - 8 && key === "meeting")
      y = rect.bottom + 18;
    else if (rect.top - 18 - height >= top + 10) y = rect.top - 18 - height;
    else y = rect.bottom + 18;
    if (y + height > bottom - 8) return hideTip();
    const describedBy = target.getAttribute("aria-describedby");
    highlighted = { target, describedBy };
    target.setAttribute(
      "aria-describedby",
      [describedBy, `tip-${key}`].filter(Boolean).join(" "),
    );
    // Position both elements relative to the window, including in the modal.
    const origin = guide.getBoundingClientRect();
    ring.style.left = rect.left - origin.left - 3 + "px";
    ring.style.top = rect.top - origin.top - 3 + "px";
    ring.style.width = rect.width + 6 + "px";
    ring.style.height = rect.height + 6 + "px";
    panel.style.left = x - origin.left + "px";
    panel.style.top = y - origin.top + "px";
  }

  function scheduleTip() {
    hideTip();
    if (dismissed || work || opener || document.hidden) return;
    tipTimer = setTimeout(() => showTip(...tipTarget()), 3500);
  }

  function dismissTip() {
    dismissed = true;
    const returnFocus = guide.contains(document.activeElement);
    hideTip();
    if (returnFocus) control("hint").focus({ preventScroll: true });
  }

  for (const type of ["pointerdown", "focusin", "keydown"]) {
    demo.addEventListener(type, (event) => {
      if (guide.contains(event.target) || event.key === "Escape") return;
      scheduleTip();
    });
  }
  demo.addEventListener("pointermove", () => {
    if (guide.hidden) scheduleTip();
  });
  window.addEventListener("scroll", scheduleTip, { passive: true });
  demo.addEventListener("wheel", scheduleTip, { passive: true });
  // Following the transcript doesn't move the highlighted control in the sidebar.
  demo.addEventListener(
    "scroll",
    ({ target }) => {
      if (highlighted && target.contains(highlighted.target)) scheduleTip();
    },
    { capture: true, passive: true },
  );
  window.addEventListener("resize", scheduleTip);
  document.addEventListener("visibilitychange", scheduleTip);

  function menu(open) {
    demo.classList.toggle("menu-open", open);
    control("menu").setAttribute("aria-expanded", String(open));
    find(".demo-window").inert = open;
    if (open) {
      sidebar.querySelector(".demo-destinations").scrollTop = 0;
      control("closeNav").focus({ preventScroll: true });
    }
  }

  function expand() {
    if (!dialog.showModal || dialog.open) return;
    dialog.append(demo);
    dialog.returnValue = "";
    dialog.showModal();
    updateHint();
  }

  dialog.addEventListener("close", () => {
    menu(false);
    showActions();
    stage.prepend(demo);
    updateHint();
    if (dialog.returnValue !== "download") control("expand").focus();
  });

  function updateNavigation() {
    const { step, title } = page.dataset;
    const editing = step === "adapt" || step === "changed";
    let current = step;
    if (step === "meeting") current = "today";
    else if (step === "file") current = "files";
    else if (editing) current = "changed";
    else if (!context.hidden) current = "chat";
    find(".topic-tab strong").textContent = title;
    const chat = pages.get(conversation()).dataset.title;
    for (const label of demo.querySelectorAll('[data-go="chat"] span'))
      label.textContent = chat;
    for (const view of demo.querySelectorAll(
      '[data-go="today"], [data-installed]',
    ))
      view.hidden = !built;
    sidebar.querySelector('[data-go="changed"]').hidden = !rule && !editing;
    for (const button of demo.querySelectorAll(
      ".demo-sidebar [data-go],.demo-actions [data-go]",
    )) {
      button.setAttribute(
        "aria-current",
        String(button.dataset.go === current),
      );
    }
    control("reset").hidden = visits.length === 1;
    control("motion").hidden = page.dataset.step !== "request";
    control("back").disabled = position === 0;
    control("forward").disabled = position === visits.length - 1;
  }

  function conversation() {
    if (built || page.dataset.step === "done") return "done";
    return visits.lastIndexOf("choose", position) < 0 ? "chat" : "choose";
  }

  function reviewed() {
    return pages.get(visits[position + 1])?.dataset.step === "file";
  }

  function updateHint() {
    dismissed = false;
    control("hint").disabled = !!work;
    control("about").disabled = !!work;
    scheduleTip();
    const { step } = page.dataset;
    const finished = rule && (step === "today" || step === "meeting");
    let message = page.dataset.hint;
    if (work)
      message = work.option.dataset.rule
        ? hint.dataset.updating
        : hint.dataset.building;
    else if (finished) message = hint.dataset.finished;
    else if (step === "meeting" && reviewed()) message = hint.dataset.reviewed;
    else if ((step === "done" || step === "changed") && !sidebar.offsetWidth)
      message = hint.dataset.drawer;
    hint.querySelector("a").hidden = !finished;
    const number = steps.indexOf(step) + 1;
    hint.querySelector("b").textContent =
      number && !finished ? `${number} / ${steps.length}` : "";
    hint.querySelector("span").textContent = message;
  }

  function show() {
    menu(false);
    if (page) page.hidden = true;
    page = pages.get(visits[position]);
    page.hidden = false;
    displayFiles();
    context.hidden = !page.querySelector(".demo-chat");
    page.scrollTop = 0;
    const guests = page.querySelector(".demo-guests");
    if (guests) guests.scrollTop = 0;
    updateNavigation();
    updateHint();
    if (demo.hidden) return;
    const focus = page.dataset.step === "files" ? tree : page;
    focus.focus({ preventScroll: true });
    const transcript = page.querySelector(".demo-scroll");
    if (transcript) transcript.scrollTop = transcript.scrollHeight;
  }

  function go(id) {
    if (visits[position] !== id) {
      position += 1;
      visits.splice(position, visits.length, id);
    }
    show();
  }

  function adapt(option) {
    rule = option?.dataset.rule;
    const mode = rule ?? "topics";
    const detail = { promises: "promise", topics: "topic" }[mode];
    for (const row of demo.querySelectorAll("[data-detail]"))
      row.hidden = row.dataset.detail !== detail;
    for (const choice of demo.querySelectorAll("[data-rule]"))
      choice.hidden = choice.dataset.rule === mode;
    const label = find(".demo-rule");
    label.hidden = mode === "topics";
    label.textContent = option?.textContent.trim() || "";
  }

  function finish() {
    if (!work) return;
    const { option, timer, transcript, beats } = work;
    clearTimeout(timer);
    work = null;
    for (const row of beats) row.hidden = false;
    const pending = page.querySelector(".demo-pending");
    if (pending.contains(document.activeElement))
      page.focus({ preventScroll: true });
    pending.hidden = true;
    if (option.dataset.calendar) {
      built = true;
      find("[data-provider]").textContent = option.textContent.trim();
      adapt();
    } else adapt(option);
    transcript.scrollTop = transcript.scrollHeight;
    updateNavigation();
    updateHint();
    // Keep the new view in keyboard reach without interrupting someone reading the work history.
    if (page.matches(":focus-visible")) {
      const [, next] = tipTarget();
      next.focus({ preventScroll: true });
    }
  }

  function reveal() {
    const { beats, transcript } = work;
    if (work.index === beats.length - 1) return finish();
    beats[work.index].hidden = false;
    work.index += 1;
    transcript.scrollTop = transcript.scrollHeight;
    work.timer = setTimeout(reveal, 720);
  }

  function simulate(option) {
    const editing = !!option.dataset.rule;
    const id = editing ? "changed" : "done";
    if (!editing) {
      built = false;
      adapt();
    }
    const conversation = pages.get(id);
    const transcript = conversation.querySelector(".demo-scroll");
    const beats = [...transcript.querySelectorAll("[data-beat]")];
    for (const row of beats) row.hidden = true;
    for (const details of transcript.querySelectorAll("details"))
      details.open = details.classList.contains("demo-history");
    transcript.querySelector("[data-reply]").textContent = editing
      ? option.dataset.prompt
      : option.textContent.trim();
    if (editing) {
      transcript.querySelector(".demo-history p").textContent =
        option.dataset.change;
      transcript.querySelector(".demo-result p").textContent =
        option.dataset.result;
    }
    conversation.querySelector(".demo-pending").hidden = false;
    work = { option, beats, transcript, index: 0 };
    go(id);
    if (reduced.matches) finish();
    else work.timer = setTimeout(reveal, 320);
  }

  function reset() {
    clearTimeout(work?.timer);
    work = null;
    built = false;
    adapt();
    search.value = "";
    filterFiles();
    explorer.classList.remove("tree-closed");
    tree.querySelector(".file-tree").scrollTop = 0;
    visits.splice(1);
    position = 0;
    demo.classList.remove("sidebar-collapsed");
    show();
  }

  demo.addEventListener("click", (event) => {
    if (event.target.closest(".demo-hint a")) return dialog.close("download");
    if (event.target.matches(".demo-scrim")) {
      control("closeNav").click();
      return;
    }
    const button = event.target.closest("button");
    if (!button) return;
    const { action, go: destination, calendar, rule: choice } = button.dataset;
    if (toggles.includes(button))
      return showActions(opener === button ? null : button);
    if (opener) showActions();
    if (action === "motion") {
      const paused = demo.classList.toggle("cue-paused");
      button.title = paused ? button.dataset.resume : button.dataset.pause;
      button.setAttribute("aria-label", button.title);
      return;
    }
    if (action === "dismiss") return dismissTip();
    if (action === "hint" || action === "about") {
      // Wait for pending scroll events from the transcript or keyboard focus.
      const current = page;
      requestAnimationFrame(() => {
        if (page !== current) return;
        if (action === "about") showTip("about", button);
        else showTip(...tipTarget());
        if (!guide.hidden)
          hint.querySelector(".sr-only").textContent = panel.querySelector(
            "[data-tip]:not([hidden]) p",
          ).textContent;
      });
      return;
    }
    if (action === "source")
      return setSource(page.querySelector(".demo-source").hidden);
    if (action === "hideFiles") {
      explorer.classList.add("tree-closed");
      control("showFiles").focus({ preventScroll: true });
      return;
    }
    if (action === "showFiles" && explorer.classList.contains("tree-closed")) {
      explorer.classList.remove("tree-closed");
      displayFiles();
      tree.focus({ preventScroll: true });
      return;
    }
    if (action === "expand") return expand();
    if (action === "close") return dialog.close();
    if (action === "skip") return finish();
    if (action === "reset") return reset();
    if (action === "menu" || action === "collapse" || action === "closeNav") {
      if (compact.matches && action === "menu") expand();
      if (compact.matches) menu(action === "menu");
      else demo.classList.toggle("sidebar-collapsed", action === "collapse");
      if (action !== "menu") control("menu").focus({ preventScroll: true });
      updateHint();
      return;
    }
    if (
      !dialog.open &&
      destination === "choose" &&
      (compact.matches || innerHeight < 740)
    )
      expand();
    if (!dialog.open)
      demo.scrollIntoView({
        block: destination === "choose" ? "start" : "nearest",
        behavior: "instant",
      });
    // Leaving the chat settles its scripted work, never a delayed navigation.
    finish();
    if (calendar || choice) simulate(button);
    else if (action === "showFiles" || action === "closeFile") go("files");
    else if (destination === "chat") go(conversation());
    else if (destination === "changed" && !rule) go("adapt");
    else if (destination) go(destination);
    else if (action === "back" || action === "forward") {
      const source =
        action === "back" && ["file", "meeting"].includes(page.dataset.step)
          ? page.dataset.screen
          : null;
      position += action === "back" ? -1 : 1;
      show();
      if (source)
        (page.dataset.step === "files" ? tree : page)
          .querySelector(`[data-go="${source}"]`)
          ?.focus();
    } else if (action === "closeTab" || action === "newTab") go("views");
  });

  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    if (opener) {
      event.preventDefault();
      opener.focus({ preventScroll: true });
      showActions();
    } else if (!guide.hidden) {
      event.preventDefault();
      dismissTip();
    } else if (demo.classList.contains("menu-open")) {
      event.preventDefault();
      menu(false);
      control("menu").focus({ preventScroll: true });
      updateHint();
    }
  });
  compact.addEventListener("change", () => {
    showActions();
    menu(false);
    demo.classList.remove("sidebar-collapsed");
    updateHint();
  });
  reduced.addEventListener("change", () => {
    if (reduced.matches) finish();
  });
  adapt();
  show();
  stage.querySelector(".demo-static").hidden = true;
  demo.hidden = false;

  if ("IntersectionObserver" in window) {
    const cue = find(".send-cue");
    const observer = new IntersectionObserver((entries) => {
      cue.classList.toggle("point", entries.at(-1).isIntersecting);
    });
    observer.observe(cue);
  }
})();
