import { meetings, icon } from "./meeting-demo.mjs";

export function renderHeroPreview(text) {
  const d = (key) => text("demo." + key);
  const t = (key) => text("hero.scene." + key);
  const agenda = meetings
    .map(
      ({ id, time, guests }) => `
    <div class="day-event day-${id}">
      <time>${time}</time>
      <div>
        <strong>${d(id)}</strong>
        <span>${guests.map((person) => d(person + ".name")).join(" · ")}</span>
        <div>${id === "launch" ? t(id) : d(guests[0] + ".topic")}</div>
      </div>
    </div>`,
    )
    .join("");
  const calendar = icon("calendar");
  const spark = `<svg class="reel-spark" viewBox="0 0 52 54" fill="currentColor">
    <path d="M22 4Q22 26 3 28Q22 29 22 51Q24 29 42 28Q24 26 22 4Z"/>
    <path d="M42 0Q42 10 33 11Q42 12 42 21Q43 12 52 11Q43 10 42 0Z"/>
  </svg>`;
  const message = (key) => `<div class="reel-message">
    <div><span class="reel-typed"></span><span class="reel-unsent">${t(key)}</span></div>
    <div class="reel-send">${icon("arrow")}</div>
  </div>`;
  const chat = `<div class="reel-chat">
    <div class="reel-tab">${icon("chat")}${d("newChat")}${icon("more")}</div>
    ${message("question")}
    <div class="reel-response">
      <strong>${t("thursday")}</strong>
      <div><b>10:00 · ${t("print")}</b>${t("samples")}</div>
      <div><b>14:00 · ${t("studio")}</b>${t("lights")}</div>
    </div>
  </div>`;
  const build = `<div class="reel-build">
    <div class="reel-tab">${icon("plugins")}${d("chat")}${icon("more")}</div>
    ${message("request")}
    <div class="reel-work">${["calendar", "notes", "create"]
      .map(
        (key) =>
          `<div>${icon("check")}${key === "create" ? d("calls.create") : t(key)}</div>`,
      )
      .join("")}</div>
  </div>`;
  const thought = `<div class="reel-thought">
    <div class="reel-bubble">
      <div class="reel-again">${t("again")}</div>
      <div class="reel-idea">
        <span>${t("idea")}<svg viewBox="0 0 280 18"><path pathLength="1" d="M4 13 Q111 -2 276 9"/></svg></span>
        <div class="reel-sketch">${calendar}<div><i></i><i></i><i></i></div></div>
      </div>
    </div>
    ${spark}
  </div>`;
  const controls = `<div class="reel-controls" hidden>
    <button class="reel-pause" type="button" aria-label="${t("pause")}" title="${t("pause")}" data-pause="${t("pause")}" data-resume="${t("resume")}">
      <svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true"><path d="M4 3h4v14H4zm8 0h4v14h-4z"/><path d="M5 3l12 7-12 7z"/></svg>
    </button>
    <button class="reel-skip" type="button" aria-label="${t("skip")}" title="${t("skip")}">
      <svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true"><path d="M3 3l10 7-10 7zm11 0h3v14h-3z"/></svg>
    </button>
  </div>`;
  return `<div class="hero-reel">
    <div class="reel-scene" role="img" tabindex="-1" aria-label="${t("alt")}">
      <div class="reel-window" aria-hidden="true">
        <div class="reel-bar"><i></i>${d("window")}</div>
        <div class="reel-camera">
          <div class="reel-side">
            <img src="/design/brand/assets/wordmark.svg" width="104" height="32" alt="">
            <b>${d("tools")}</b>
            <div>${icon("folder")}${d("files")}</div>
            <div class="reel-today">${calendar}${d("today")}${spark}
              <svg class="reel-cursor" viewBox="0 0 26 32"><path fill="var(--ink)" stroke="white" stroke-width="1.5" stroke-linejoin="round" d="M2 2l21 16-10 1 5 10-5 2-5-10-6 7Z"/></svg>
            </div>
            <b>${d("conversations")}</b>
            <div class="reel-plugin">${icon("plugins")}${d("name")}</div>
            <div>${icon("chat")}${d("newChat")}</div>
          </div>
          <div class="reel-pane">
            ${chat}${build}
            <div class="reel-field">${icon("plus")}<span>${d("message")}</span>${icon("mic")}${icon("arrow")}</div>
            <div class="reel-board">
              <div class="reel-title">${calendar}${d("today")}<span>${d("date")}</span></div>
              <div class="day-list">${agenda}</div>
            </div>
          </div>
        </div>
        ${thought}
        <div class="reel-morning">
          <div class="reel-sun"></div><span>${t("morning")}</span>
        </div>
      </div>
      <div class="reel-bend" aria-hidden="true">
        <div class="reel-actor"><img src="/design/brand/bend/svg/rest-welcome.svg" width="320" height="320" alt=""></div>
        <img class="reel-thinker" src="/design/brand/bend/svg/rest-thinking.svg" width="320" height="320" alt="">
      </div>
    </div>
    ${controls}
  </div>`;
}
