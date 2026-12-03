/* global document, ResizeObserver */
const element = (id) => document.getElementById(id);
const review = element("review");
const list = element("files");
const stage = element("stage");
const viewport = element("viewport");
const amount = element("amount");
const modes = [...document.querySelectorAll("button[data-mode]")];
const sides = ["before", "after"].map((side) => {
  const pane = stage.querySelector(`.${side}`);
  return {
    side,
    image: pane.querySelector("img"),
    message: pane.querySelector("p"),
  };
});

let files = [];
let buttons = [];
let index = 0;
let preferredMode = "split";
let loadFailed = false;
const amounts = { swipe: 50, onion: 50 };

function fitImages() {
  const split = stage.dataset.mode === "split";
  const availableWidth = split
    ? (viewport.clientWidth - 12) / 2
    : viewport.clientWidth;
  const visible = sides
    .map(({ image }) => image)
    .filter((image) => !image.hidden);
  const width = visible.length
    ? Math.max(...visible.map((image) => image.naturalWidth))
    : 4;
  const height = visible.length
    ? Math.max(...visible.map((image) => image.naturalHeight))
    : 3;
  const scale = Math.max(
    0,
    Math.min(availableWidth / width, viewport.clientHeight / height),
  );
  stage.style.setProperty("--frame-width", `${scale * width}px`);
  stage.style.setProperty("--frame-height", `${scale * height}px`);
  for (const image of visible)
    image.style.width = `${image.naturalWidth * scale}px`;
}

function setAmount(value) {
  const mode = stage.dataset.mode;
  amounts[mode] = Math.max(0, Math.min(100, Math.round(value)));
  amount.value = amounts[mode];
  element("percentage").textContent = `${amount.value}%`;
  stage.style.setProperty("--amount", `${amount.value}%`);
}

function renderMode() {
  const paired = !loadFailed && files[index].before && files[index].after;
  const mode = paired ? preferredMode : "split";
  stage.dataset.mode = mode;
  for (const button of modes) {
    button.disabled = !paired && button.dataset.mode !== "split";
    button.setAttribute("aria-pressed", String(button.dataset.mode === mode));
  }
  element("adjustment").hidden = mode === "split";
  element("adjust-keys").hidden = mode === "split";
  if (mode !== "split") {
    element("amount-label").textContent =
      mode === "swipe" ? "Divider" : "Worktree opacity";
    setAmount(amounts[mode]);
  }
  fitImages();
}

function displayPath(path) {
  return path
    .replace("client/app/tests/visual/baselines/", "App / ")
    .replace("website/visual/baselines/", "Website / ");
}

function select(next) {
  if (next < 0 || next >= files.length) return;
  const restoreFocus = list.contains(document.activeElement);
  buttons[index].removeAttribute("aria-current");
  buttons[index].tabIndex = -1;
  index = next;
  loadFailed = false;
  buttons[index].setAttribute("aria-current", "true");
  buttons[index].tabIndex = 0;
  if (restoreFocus) buttons[index].focus({ preventScroll: true });
  buttons[index].scrollIntoView({ block: "nearest" });
  const file = files[index];
  const heading = element("selection");
  heading.textContent = `${index + 1} / ${files.length} · ${displayPath(file.path)}`;
  heading.title = file.path;

  for (const { side, image, message } of sides) {
    image.hidden = true;
    message.hidden = false;
    message.textContent = file[side]
      ? "Loading…"
      : side === "before"
        ? "Not on origin/main"
        : "Not in the worktree";
    if (file[side]) image.src = `/image/${index}/${side}`;
    else image.removeAttribute("src");
  }
  renderMode();
}

function chooseMode(button) {
  if (button.disabled) return;
  preferredMode = button.dataset.mode;
  renderMode();
}

for (const { image, message } of sides) {
  image.addEventListener("load", () => {
    image.hidden = false;
    message.hidden = true;
    fitImages();
  });
  image.addEventListener("error", () => {
    message.textContent = "Could not load this screenshot. Reopen the review.";
    loadFailed = true;
    renderMode();
  });
}

for (const button of modes)
  button.addEventListener("click", () => chooseMode(button));
amount.addEventListener("input", () => setAmount(amount.valueAsNumber));
new ResizeObserver(fitImages).observe(viewport);

function moveDivider(event) {
  const { left, width } = stage.getBoundingClientRect();
  if (width) setAmount(((event.clientX - left) / width) * 100);
}

stage.addEventListener("pointerdown", (event) => {
  if (stage.dataset.mode !== "swipe" || event.button !== 0) return;
  stage.setPointerCapture(event.pointerId);
  moveDivider(event);
});
stage.addEventListener("pointermove", (event) => {
  if (
    stage.dataset.mode === "swipe" &&
    stage.hasPointerCapture(event.pointerId)
  )
    moveDivider(event);
});
stage.addEventListener("dragstart", (event) => {
  if (stage.dataset.mode === "swipe") event.preventDefault();
});

document.addEventListener("keydown", (event) => {
  if (
    review.hidden ||
    event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    event.shiftKey
  )
    return;
  const key = event.key;
  if (key === "j" || key === "k") {
    select(index + (key === "j" ? 1 : -1));
  } else if (
    list.contains(event.target) &&
    (key === "ArrowDown" || key === "ArrowUp")
  ) {
    select(index + (key === "ArrowDown" ? 1 : -1));
  } else if (["1", "2", "3"].includes(key)) {
    chooseMode(modes[Number(key) - 1]);
  } else if (
    !element("adjustment").hidden &&
    event.target !== amount &&
    (key === "ArrowLeft" || key === "ArrowRight")
  ) {
    setAmount(amount.valueAsNumber + (key === "ArrowLeft" ? -5 : 5));
  } else {
    return;
  }
  event.preventDefault();
});

try {
  const manifest = await fetch("/manifest.json");
  if (!manifest.ok) throw new Error();
  const data = await manifest.json();
  files = data.files;
  const baseline = element("baseline");
  baseline.textContent = `origin/main @ ${data.commit.slice(0, 12)} → worktree`;
  baseline.title = data.commit;
  if (files.length) {
    buttons = files.map(({ path, before, after }, id) => {
      const row = document.createElement("li");
      const button = document.createElement("button");
      button.type = "button";
      button.tabIndex = -1;
      button.title = path;
      button.textContent = displayPath(path);
      const status = document.createElement("small");
      status.textContent =
        before && after ? "Changed" : after ? "Added" : "Removed";
      button.append(status);
      button.addEventListener("click", () => select(id));
      row.append(button);
      return button;
    });
    list.append(...buttons.map((button) => button.parentElement));
    element("message").hidden = true;
    review.hidden = false;
    select(0);
  } else {
    element("message").textContent =
      "No screenshot changes compared with origin/main.";
  }
} catch {
  element("message").textContent =
    "Could not load the screenshot review. Reopen it from the terminal.";
}
