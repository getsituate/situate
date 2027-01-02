const copy = {
  schedule: "Meeting schedule",
  empty: "No meetings today.",
  attendees: "Attendees",
  sources: "View sources",
  takeNotes: "Take notes",
  viewNotes: "View notes",
  notes: "My notes",
  placeholder: "Decisions and next steps",
  save: "Save notes",
  unsaved: "Unsaved",
  saving: "Saving…",
  saved: "Saved",
};

export function meetings({ vue, ui }) {
  const { h } = vue;
  // Keep drafts across page changes without sharing them between shells.
  const sessions = new WeakMap();

  function briefing({ id, title, people, sections }, props) {
    return h("div", { class: "er-meetings-brief" }, [
      h("h2", { class: "er-title" }, title),
      id !== "daily" &&
        id !== "one-on-one" &&
        people.length > 0 &&
        h("p", { class: "er-meta" }, `${copy.attendees}: ${people.join(", ")}`),
      ...sections.map(({ title, lines, staging }) => {
        const { state, accessFromSlack } = props.model;
        return h(
          "section",
          {
            class: staging
              ? state.access || accessFromSlack
                ? "er-resolved"
                : "er-blocked"
              : "",
          },
          [
            h("h3", title),
            h("div", [
              lines.length === 1
                ? h("p", lines[0])
                : h(
                    "ul",
                    lines.map((line) => h("li", line)),
                  ),
              staging &&
                !accessFromSlack &&
                h(
                  "button",
                  {
                    type: "button",
                    class: "er-link",
                    disabled: props.busy,
                    onClick: () => props.save({ access: !state.access }),
                  },
                  state.access ? "Reopen blocker" : "Mark resolved",
                ),
            ]),
          ],
        );
      }),
    ]);
  }

  function sources(evidence) {
    if (!evidence.length) return null;
    return h(ui.SituateDisclosure, { label: copy.sources }, () =>
      h(
        "div",
        { class: "er-evidence" },
        evidence.map(({ label, text }) =>
          h("div", [h("strong", label), h("p", text)]),
        ),
      ),
    );
  }

  return vue.defineComponent({
    props: ["model", "selection", "busy", "go", "save"],
    setup(props) {
      if (!sessions.has(props.save)) {
        sessions.set(
          props.save,
          vue.reactive({ drafts: new Map(), pending: null }),
        );
      }
      const state = sessions.get(props.save);
      const hasNote = (id) => Object.hasOwn(props.model.state.notes, id);
      const saved = (id) => (hasNote(id) ? props.model.state.notes[id] : "");
      const note = (id) => state.drafts.get(id) ?? saved(id);
      const dirty = (id) => note(id) !== saved(id);
      const blocked = (id) =>
        props.busy || state.pending !== null || !dirty(id);

      function progress(id) {
        if (state.pending === id) return copy.saving;
        return dirty(id) ? copy.unsaved : "";
      }

      function edit(id, text) {
        if (state.pending !== id && text === saved(id)) state.drafts.delete(id);
        else state.drafts.set(id, text);
      }

      async function save(id) {
        if (blocked(id)) return;
        const text = note(id);
        state.pending = id;
        try {
          const ok = await props.save({
            notes: { ...props.model.state.notes, [id]: text },
          });
          if (ok && state.drafts.get(id) === text) state.drafts.delete(id);
        } finally {
          state.pending = null;
        }
      }

      function slot({ id, start, end, title }, current) {
        const status = progress(id);
        return h(
          "button",
          {
            key: id,
            type: "button",
            "aria-current": current ? "true" : undefined,
            onClick: () => props.go("meetings", id),
          },
          [
            h("span", { class: "er-meetings-time" }, `${start}–${end}`),
            h("span", { class: "er-meetings-track", "aria-hidden": true }),
            h("span", [title, status && h("small", status)]),
          ],
        );
      }

      function editor(id) {
        const status = progress(id) || (hasNote(id) ? copy.saved : "");
        return h("div", { class: "er-meetings-editor" }, [
          h(ui.SituateTextarea, {
            "aria-label": copy.notes,
            modelValue: note(id),
            "onUpdate:modelValue": (text) => edit(id, text),
            placeholder: copy.placeholder,
            rows: 5,
          }),
          h("div", { class: "er-meetings-actions" }, [
            h("span", { class: "er-meta", role: "status" }, status),
            h(
              "button",
              {
                class: "er-action",
                type: "button",
                disabled: blocked(id),
                "aria-busy": state.pending === id,
                onClick: () => save(id),
              },
              copy.save,
            ),
          ]),
        ]);
      }

      return () => {
        const ordered = [...props.model.meetings].sort((a, b) =>
          a.start.localeCompare(b.start),
        );
        const active =
          ordered.find((m) => m.id === props.selection) ?? ordered[0];
        if (!active) return h("p", { class: "er-meta" }, copy.empty);
        const { id } = active;
        const label = saved(id).trim() ? copy.viewNotes : copy.takeNotes;
        return h("div", { class: "er-meetings" }, [
          h(
            "nav",
            { "aria-label": copy.schedule },
            ordered.map((m) => slot(m, m.id === id)),
          ),
          h("article", { key: id, class: "er-panel" }, [
            briefing(active, props),
            h(ui.SituateDisclosure, { label }, () => editor(id)),
            sources(active.evidence),
          ]),
        ]);
      };
    },
  });
}

export const css = `
.er-meetings { max-width: 860px; margin-inline: auto; overflow-wrap: anywhere; }
.er-meetings nav {
  display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); margin-bottom: 22px;
}
.er-meetings nav button {
  display: grid; align-content: start; gap: 7px; padding: 8px 0; min-height: 44px;
  text-align: start; font: inherit; color: var(--er-ink); background: transparent;
  cursor: pointer; border: 0; border-radius: 10px;
}
.er-meetings nav button:hover { background: var(--er-tint); }
.er-meetings nav button[aria-current] { color: var(--er-accent); font-weight: 700; }
.er-meetings nav span { padding-inline: 10px; }
.er-meetings-time { font: 13px/1.5 var(--er-mono); color: var(--er-muted) }
.er-meetings [aria-current] .er-meetings-time { color: var(--er-accent); font-weight: 650 }
.er-meetings-track {
  display: flex; align-items: center;
  background: linear-gradient(var(--er-line), var(--er-line)) center / 100% 1px no-repeat;
}
.er-meetings-track::before {
  content: ""; width: 10px; height: 10px; border-radius: 50%; box-sizing: border-box;
  border: 1px solid var(--er-muted); background: var(--er-paper);
}
.er-meetings [aria-current] .er-meetings-track::before {
  background: var(--er-accent); border-color: var(--er-accent); outline: 3px solid var(--er-tint);
}
.er-meetings nav small { margin-inline-start: 8px; font-size: 13px; color: var(--er-amber); }
.er-meetings article.er-panel { padding: clamp(16px, 3.5cqi, 32px); padding-bottom: 16px }
.er-meetings-brief { padding-bottom: 24px; border-bottom: 1px solid var(--er-rule); margin-bottom: 8px }
.er-meetings-brief .er-title { font-size: clamp(23px, 3cqi, 28px) }
.er-meetings-brief > .er-meta { margin-top: 6px; font-size: 14px; }
.er-meetings-brief section {
  display: grid; grid-template-columns: 23% minmax(0, 1fr); gap: 20px;
  margin-top: 26px; font-size: 16px; line-height: 1.6;
}
.er-meetings-brief h3 { font-size: 15px; font-weight: 650; line-height: 1.7; display: flex; gap: 10px; align-items: baseline }
.er-meetings-brief h3::before { content: ""; width: 7px; height: 7px; border-radius: 2px; background: var(--er-line); flex: none; align-self: flex-start; margin-top: 9px }
.er-meetings-brief section:nth-of-type(2) h3::before { background: var(--er-accent) }
.er-meetings-brief .er-blocked h3::before { background: var(--er-warm) }
.er-meetings-brief .er-resolved h3::before { background: var(--er-green) }
.er-meetings-brief .er-link { min-height: 34px; font-size: 13px; margin-top: 4px }
.er-meetings-brief section > div { max-width: 62ch }
.er-meetings-brief ul { margin: 0; padding-inline-start: 1.2em; list-style: disc; }
.er-meetings-brief li::marker { color: var(--er-accent); }
.er-meetings-brief li + li { margin-top: 8px; }
.er-meetings summary { color: var(--er-muted); font-size: 14px; font-weight: 600; }
.er-meetings summary:hover { color: var(--er-accent); }
.er-meetings-editor, .er-meetings .er-evidence { padding-block: 6px 16px; }
.er-meetings-editor textarea {
  display: block; line-height: 1.5;
  color: var(--er-ink); background: var(--er-surface); border: 1px solid var(--er-muted);
}
.er-meetings-editor textarea::placeholder { color: var(--er-muted); opacity: 1; }
.er-meetings-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; margin-top: 10px; }
.er-meetings-actions button { margin-inline-start: auto; }
.er-meetings-actions button:disabled { background: var(--er-tint); color: var(--er-muted); cursor: default; }
.er-meetings :is(button, summary, textarea):focus-visible { outline: 3px solid var(--er-accent); outline-offset: -3px; }
.er-meetings .er-action:focus-visible { outline-offset: 2px; }
@container er (max-width: 700px) {
  .er-meetings nav { grid-template-columns: minmax(0, 1fr); margin-bottom: 20px; }
  .er-meetings nav button {
    grid-template-columns: min(7em, 42%) 10px minmax(0, 1fr);
    align-content: stretch; align-items: center; padding: 0 6px;
  }
  .er-meetings nav span { padding: 6px 0; }
  .er-meetings-track { align-self: stretch; background-size: 1px 100%; }
  .er-meetings-brief section { grid-template-columns: minmax(0, 1fr); gap: 6px; margin-top: 20px; }
}
`;
