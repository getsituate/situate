import { icons } from "../client/packages/ui/src/icons.ts";

export const meetings = [
  {
    id: "launch",
    folder: "website",
    time: "09:00",
    guests: ["maya", "daniel"],
  },
  { id: "catering", folder: "workshop", time: "11:00", guests: ["alex"] },
  { id: "briefing", folder: "portraits", time: "14:30", guests: ["sarah"] },
  { id: "coffee", folder: "book", time: "16:00", guests: ["james"] },
];

export function icon(name) {
  return `<svg class="situate-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${icons[name]}"/></svg>`;
}

export function renderMeetingDemo(text) {
  const t = (id) => text(`demo.${id}`);
  const control = (action, symbol, label = action) =>
    `<button type="button" data-action="${action}" aria-label="${t(label)}" title="${t(label)}">${icon(symbol)}</button>`;
  const inactive = (symbol, label) =>
    `<button type="button" disabled aria-label="${t(label)}" title="${t(label)}">${icon(symbol)}</button>`;
  const screen = (id, title, hint, content) =>
    `<div data-screen="${id}" data-step="${hint}" data-title="${title}" data-hint="${t(`step.${hint}`)}" tabindex="-1" role="group" aria-label="${title}" hidden>${content}</div>`;
  const link = (screenId, label) =>
    `<button type="button" class="demo-link" data-go="${screenId}">${label}</button>`;
  const composer = (draft = false) => `
    <div class="demo-composer">
      ${inactive("plus", "attachment")}
      ${draft ? `<span id="demo-request">${t("request")}</span>` : `<span class="demo-placeholder">${t("message")}</span>`}
      ${inactive("mic", "mic")}
      <button type="button" class="demo-send" ${draft ? 'data-go="choose" aria-describedby="demo-request"' : "disabled"} aria-label="${t("send")}" title="${t("send")}">${icon("arrow")}</button>
    </div>`;
  const choice = (action, key) => {
    const reply =
      action === "rule"
        ? ` data-prompt="${t(`prompt.${key}`)}" data-change="${t(`change.${key}`)}" data-result="${t(`result.${key}`)}"`
        : "";
    return `<button type="button" data-${action}="${key}"${reply}>${t(key)} ${icon("arrow")}</button>`;
  };
  const question = (prompt, action, options) => `
    <div class="question-prompt" role="group" aria-label="${t(prompt)}">
      <div class="question-heading">${icon("chat")} ${t(prompt)}</div>
      <div class="question-options">${options.map((key) => choice(action, key)).join("")}</div>
      <div class="demo-answer">${t("answer")}${composer()}</div>
    </div>`;
  const bubble = (message) => `<p class="demo-message">${t(message)}</p>`;
  const title = (person, earlier) =>
    `${t(`${person}.${earlier ? "prior" : "title"}`)}.md`;
  const noteId = (person, earlier) => `${person}-${earlier ? "prior" : "last"}`;
  const noteLink = (person, earlier) =>
    link(noteId(person, earlier), title(person, earlier));
  const eventTitle = ({ id, time }) => `<h3>${time} · ${t(id)}</h3>`;
  const guest = (person) => `
    <div class="demo-guest">
      <h4>${t(`${person}.name`)}</h4>
      <p class="demo-role">${t(`${person}.role`)}</p>
      <p>${t(`${person}.about`)}</p>
      <strong>${t("last")} · ${t(`${person}.date`)}</strong>
      <p>${t(`${person}.topic`)}</p>
      ${noteLink(person, false)}
      <strong>${t("earlier")}</strong>
      ${noteLink(person, true)}
    </div>`;
  const folders = meetings
    .map(({ folder: key, guests }) => {
      const files = guests.flatMap((person) =>
        [false, true].map((earlier) => ({
          person,
          earlier,
          name: title(person, earlier),
          id: noteId(person, earlier),
        })),
      );
      return {
        folder: t(`folders.${key}`),
        files: files.sort((a, b) => a.name.localeCompare(b.name, "en")),
      };
    })
    .sort((a, b) => a.folder.localeCompare(b.folder, "en"));
  const tree = `
    <div class="demo-file-list" role="group" aria-label="${t("files")}" tabindex="-1">
      <div class="file-toolbar">
        <strong>${t("files")}</strong>
        ${inactive("plus", "newFile")}
        ${control("hideFiles", "split", "toggleFiles")}
      </div>
      <label class="file-search">${icon("search")}<input type="search" autocomplete="off" spellcheck="false" aria-label="${t("searchLabel")}" placeholder="${t("search")}"></label>
      <div class="file-tree">
        ${folders
          .map(
            ({ folder, files }) => `
          <details open>
            <summary>${icon("forward")} ${icon("folder")} ${folder}</summary>
            ${files
              .map(
                ({ id, name, person }) => `
              <button type="button" data-go="${id}" data-guest="${t(`${person}.name`)}">
                ${icon("notes")}<span>${name}</span>
              </button>`,
              )
              .join("")}
          </details>`,
          )
          .join("")}
        <p aria-live="polite" hidden>${t("noFiles")}</p>
      </div>
      <div class="file-status">${t("filesCount")}<span>${t("workspace")}</span></div>
    </div>`;
  const note = ({ person, earlier, name, id }) => {
    const field = (key) => t(`${person}.${key}`);
    const heading = field(earlier ? "prior" : "title");
    const date = `${field(earlier ? "priorDate" : "date")} · ${field("name")}`;
    const paragraphs = earlier
      ? [field("priorBody"), field("about")]
      : [field("detail"), field("topic"), `${t("you")} · ${field("promise")}`];
    const markdown = [`# ${heading}`, date, ...paragraphs].join("\n\n");
    return screen(
      id,
      name,
      "file",
      `
      <article class="demo-document">
        <h3>${heading}</h3>
        <p>${date}</p>
        ${paragraphs.map((content, index) => `<p>${index === 1 && !earlier ? `<mark>${content}</mark>` : content}</p>`).join("")}
      </article>
      <pre class="demo-source" hidden>${markdown}</pre>`,
    );
  };
  const explorer = `
    <div class="demo-files" hidden>
      ${tree}
      ${screen("files", t("files"), "files", `${icon("folder")}<p>${t("select")}</p>`)}
      <div class="demo-reader" hidden>
        <div class="file-toolbar">
          ${control("showFiles", "split", "toggleFiles")}
          <div class="demo-path"><span></span><strong></strong></div>
          <button type="button" data-action="source" data-source="${t("source")}" data-read="${t("read")}">${icon("code")}<span></span></button>
          ${inactive("chat", "details")}
          ${control("closeFile", "close")}
        </div>
        ${folders.flatMap(({ files }) => files.map(note)).join("")}
        <div class="file-status">${t("markdown")}<span>${t("readOnly")}</span></div>
      </div>
    </div>`;
  const event = ({ id, time, guests }) => `
    <button type="button" class="demo-event" data-go="${id}">
      <time>${time}</time>
      <span><b>${t(id)}</b>
        <span>${guests.map((person) => t(`${person}.name`)).join(" · ")}</span>
        ${["topic", "promise"].map((field) => `<span class="demo-detail" data-detail="${field}" hidden>${guests.map((person) => t(`${person}.${field}`)).join(" ")}</span>`).join("")}
      </span>
      ${icon("forward")}
    </button>`;
  const adapt = `<button type="button" class="demo-adapt" data-go="adapt">${icon("plugins")} ${t("change")}</button>`;
  const call = (name, symbol) => `
    <details class="demo-call" data-beat hidden>
      <summary>${icon(symbol)} ${t(`calls.${name}`)} ${icon("forward")}</summary>
      <p>${t(`calls.${name}.detail`)}</p>
    </details>`;
  const work = (editing) => `
    <div class="demo-chat demo-transcript">
      <div class="demo-scroll" tabindex="0">
        ${editing ? "" : bubble("request") + `<p>${t("question")}</p>`}
        <p class="demo-message" data-reply></p>
        <details class="demo-history" open>
          <summary>${t("work")} ${icon("forward")}</summary>
          <p data-beat hidden>${editing ? "" : t("check")}</p>
          ${editing ? call("check", "plugins") : call("invites", "calendar")}
          ${call("files", "notes")}
          ${editing ? call("update", "code") : call("create", "plugins")}
        </details>
        <div class="demo-result" data-beat hidden>
          <strong>${t(editing ? "updated" : "agendaReady")}</strong>
          <p>${editing ? "" : t("ready")}</p>
        </div>
      </div>
      <div class="demo-pending" hidden>
        <img src="/design/brand/bend/mini/mini.svg" width="22" height="22" alt="">
        ${t("working")}
        <button type="button" data-action="skip" class="demo-link">${t("skip")}</button>
      </div>
      ${composer()}
    </div>`;

  const views = `
    <button type="button" data-go="files">${icon("folder")} ${t("files")}</button>
    <button type="button" data-go="today" hidden>${icon("calendar")} ${t("today")}</button>`;
  const chatLink = `<button type="button" data-go="chat">${icon("chat")} <span>${t("chat")}</span></button>`;
  const sidebar = `
    <div class="demo-sidebar" id="demo-views" role="group" aria-label="${t("workspace")}">
      <div class="demo-brand">
        <img src="/design/brand/assets/wordmark.svg" width="104" height="32" alt="${text("brand")}" />${icon("chevron")}
        ${control("collapse", "collapse")}${control("closeNav", "close")}
      </div>
      <div class="demo-destinations">
        <span class="demo-workspace-name">${t("workspace")}</span>
        <div class="demo-label"><strong>${t("tools")}</strong><button type="button" data-go="views">${t("toolsMore")}${icon("forward")}</button></div>
        ${views}
        <div class="demo-label"><strong>${t("conversations")}</strong>${inactive("plus", "newChat")}</div>
        <button type="button" data-go="changed" hidden><span>${t("adaptTitle")}</span>${icon("more")}</button>
        <button type="button" data-go="chat"><span>${t("chat")}</span>${icon("more")}</button>
        <button type="button" disabled>${t("newChat")}</button>
        <button type="button" class="demo-archive" disabled>${icon("forward")} ${t("archive")}</button>
      </div>
      <div class="demo-sidebar-footer">
        <button type="button" data-go="plugins">${icon("plugins")} ${t("plugins")}</button>
        <button type="button" disabled>${icon("settings")} ${t("settings")}</button>
      </div>
    </div>`;

  const tips = [
    "request",
    "choose",
    "drawer",
    "reopen",
    "done",
    "today",
    "meeting",
    "file",
    "files",
    "browse",
    "reviewed",
    "adapt",
    "changed",
    "promises",
    "topics",
    "simple",
    "conversation",
    "about",
  ];
  const guide = `
    <div class="demo-guide" hidden>
      <div class="guide-target"></div>
      <div class="guide-panel" role="note">
        ${control("dismiss", "close")}
        ${tips.map((key) => `<div id="tip-${key}" data-tip="${key}" hidden><strong>${t(`hint.${key}.title`)}</strong><p>${t(`hint.${key}.body`)}</p></div>`).join("")}
      </div>
    </div>`;

  return `<div class="meeting-stage">
    <div class="meeting-demo" role="group" aria-labelledby="demo-label" hidden>
      <div class="demo-bar">
        <span id="demo-label">${t("label")}</span>
        <button type="button" data-action="reset" aria-label="${t("reset")}" title="${t("reset")}" hidden>${icon("history")}<span>${t("reset")}</span></button>
        ${control("hint", "info")}
        ${control("expand", "expand", "expand")}
        ${control("close", "close", "close")}
      </div>
      <div class="demo-shell">
        <div class="demo-title"><span aria-hidden="true"><i></i><i></i><i></i></span>${t("window")}</div>
        <div class="demo-scrim"></div>
        ${sidebar}
        <div class="demo-window">
          <div class="tab-header">
            <button type="button" data-action="menu" aria-label="${t("navigation")}" aria-controls="demo-views" aria-expanded="false">${icon("menu")}</button>
            <div class="topic-tab"><strong></strong>${control("closeTab", "close")}</div>
            <div class="demo-tab-actions">${control("newTab", "plus")}${control("actions", "more")}</div>
            ${control("back", "back")}${control("forward", "forward")}${control("mobileActions", "more", "actions")}${inactive("split", "split")}
          </div>
          <div class="demo-context" hidden>
            ${t("development")}${control("about", "info", "development")}${control("options", "more", "actions")}
          </div>
          <div class="demo-actions" id="demo-actions" role="group" aria-label="${t("actions")}" hidden>
            ${chatLink}
            ${views}
            <div data-installed hidden>${adapt}</div>
          </div>
          <div class="demo-pages">
            ${screen(
              "chat",
              t("chat"),
              "request",
              `
              <div class="demo-chat demo-new">
                <img src="/design/brand/bend/svg/wave-welcome.svg" width="86" height="86" alt="">
                <h3>${t("greeting")}</h3>
                ${composer(true)}
              </div>`,
            )}
            ${screen(
              "choose",
              t("name"),
              "choose",
              `
              <div class="demo-chat">${bubble("request")}
                <p>${t("response")}</p>
                ${question("question", "calendar", ["google", "microsoft"])}
              </div>`,
            )}
            ${screen("done", t("name"), "done", work(false))}
            ${screen("changed", t("adaptTitle"), "changed", work(true))}
            ${screen("views", t("newTab"), "views", `<div class="demo-picker"><h3>${t("tools")}</h3>${views}${chatLink}</div>`)}
            ${screen("plugins", t("plugins"), "plugins", `<div class="demo-picker"><h3>${t("plugins")}</h3>${chatLink}<div data-installed hidden><h4>${t("today")}</h4>${adapt}</div></div>`)}
            ${screen(
              "today",
              t("today"),
              "today",
              `
              <div class="demo-heading">
                <div><h3>${t("date")}</h3><span data-provider></span><strong class="demo-rule" hidden></strong></div>
                ${adapt}
              </div>
              <div class="demo-agenda">${meetings.map(event).join("")}</div>`,
            )}
            ${meetings
              .map((item) =>
                screen(
                  item.id,
                  t("today"),
                  "meeting",
                  `
              <div class="demo-heading">${eventTitle(item)}${adapt}</div>
              <div class="demo-guests">${item.guests.map(guest).join("")}</div>`,
                ),
              )
              .join("")}
            ${screen(
              "adapt",
              t("adaptTitle"),
              "adapt",
              `
              <div class="demo-chat">${bubble("askChange")}
                ${question("which", "rule", ["promises", "topics", "simple"])}
              </div>`,
            )}
            ${explorer}
          </div>
        </div>
        ${guide}
      </div>
      <div class="demo-hint" data-building="${t("step.build")}" data-updating="${t("step.updating")}" data-drawer="${t("step.drawer")}" data-reviewed="${t("step.reviewed")}" data-finished="${t("step.finished")}">
        <div role="status" aria-atomic="true"><b></b><span></span><span class="sr-only"></span></div>
        <a href="#download" hidden>${text("hero.action")}</a>
      </div>
    </div>
    <dialog class="meeting-full" aria-label="${t("name")}"></dialog>
    <div class="demo-static">
      <p>${t("static")}</p>${eventTitle(meetings[0])}
      ${meetings[0].guests.map((person) => `<details><summary>${t(`${person}.name`)} · ${title(person, false)}</summary><p>${t(`${person}.topic`)} ${t(`${person}.detail`)}</p></details>`).join("")}
    </div>
  </div>`;
}
