import { today, css as todayCss } from "./today.js";
import { queue, css as queueCss } from "./queue.js";
import { meetings, css as meetingsCss } from "./meetings.js";
import { routine } from "./routine.js";
import { styles } from "./styles.js";

const pages = {
  today: ["Today", "sun", today],
  queue: ["Ready for review", "tasks", queue],
  meetings: ["Meetings", "calendar", meetings],
  routine: ["Morning routine", "settings", routine],
};

function mark(h) {
  return h(
    "svg",
    {
      class: "er-mark",
      width: 34,
      height: 34,
      viewBox: "0 0 34 34",
      "aria-hidden": "true",
      fill: "none",
    },
    [
      h("rect", { width: 34, height: 34, rx: 10, fill: "var(--er-ink)" }),
      ...[6, 11].map((r) =>
        h("circle", {
          cx: 17,
          cy: 17,
          r,
          stroke: "var(--er-paper)",
          opacity: 0.48,
        }),
      ),
      h("path", {
        d: "M17 17H28A11 11 0 0 0 25 9Z",
        fill: "var(--er-paper)",
        opacity: 0.3,
      }),
      h("path", {
        d: "M17 17L25 9",
        stroke: "var(--er-paper)",
        "stroke-width": 1.8,
        "stroke-linecap": "round",
      }),
      h("circle", { cx: 17, cy: 17, r: 2, fill: "var(--er-paper)" }),
      h("circle", { cx: 10, cy: 22, r: 2.4, fill: "var(--er-warm)" }),
    ],
  );
}

export default function defineUI(host) {
  const { vue, ui, service } = host;
  const { h, ref, shallowRef, nextTick } = vue;
  const views = Object.fromEntries(
    Object.entries(pages).map(([id, [, , factory]]) => [id, factory(host)]),
  );
  const css = [styles, todayCss, queueCss, meetingsCss].join("\n");
  const component = vue.defineComponent({
    inheritAttrs: false,
    setup() {
      const page = ref("today");
      const selection = vue.reactive({ today: "" });
      const snapshot = shallowRef(null);
      const busy = ref(false);
      const error = ref("");
      const start = ref(null);
      const updated = ref(false);
      let checking = false;
      let timer;
      // Activity publishes its own revision. A check must never overtake a save
      // or advance the edit base for an unsaved draft from another view.
      async function checkBoard() {
        const previous = snapshot.value;
        if (
          !previous ||
          checking ||
          busy.value ||
          error.value ||
          globalThis.document?.hidden
        )
          return;
        checking = true;
        try {
          const result = await service.invoke("checkBoard", {
            boardRevision: previous.boardRevision,
          });
          if (
            timer != null &&
            !result.unchanged &&
            snapshot.value === previous &&
            !busy.value &&
            result.revision === previous.revision
          ) {
            snapshot.value = result;
          }
        } catch {
          if (timer != null && snapshot.value === previous && !busy.value)
            error.value =
              "Couldn’t check for a new briefing. Your current plan is still available.";
        } finally {
          checking = false;
        }
      }
      function go(id, target) {
        const changed = page.value !== id;
        selection[id] = target ?? selection[id] ?? "";
        page.value = id;
        if (changed)
          nextTick(() => {
            start.value?.focus({ preventScroll: true });
            if (start.value?.getBoundingClientRect().top < 0)
              start.value.scrollIntoView({ block: "start" });
          });
      }
      async function run(patch) {
        if (busy.value) return false;
        busy.value = true;
        error.value = "";
        updated.value = false;
        try {
          const response = patch
            ? await service.invoke("saveDay", {
                revision: snapshot.value.revision,
                patch,
              })
            : await service.invoke("prepareMorning", {});
          if (response.conflict) {
            error.value =
              "The day changed in another view. Reload the records and check your edits before saving again.";
            return false;
          }
          updated.value = !patch && Boolean(snapshot.value);
          snapshot.value = response;
          if (response.warning)
            error.value =
              "Saved, but Situate reported a problem with history or draft cleanup. Check the file before editing again.";
          return true;
        } catch {
          error.value = patch
            ? "Could not confirm the save. Reload the records to check the result."
            : "Couldn’t prepare your day. Check that the morning sources are available.";
          return false;
        } finally {
          busy.value = false;
        }
      }
      const reload = () => run();
      vue.onMounted(() => {
        reload();
        timer = globalThis.setInterval(checkBoard, 30000);
        globalThis.addEventListener("focus", checkBoard);
      });
      vue.onBeforeUnmount(() => {
        globalThis.removeEventListener("focus", checkBoard);
        globalThis.clearInterval(timer);
        timer = null;
      });
      return () => {
        const model = snapshot.value?.model;
        if (!model)
          return h(
            "div",
            { role: "status" },
            error.value
              ? [
                  h("p", error.value),
                  h(ui.SituateButton, { onClick: reload }, () => "Try again"),
                ]
              : "Preparing the morning…",
          );
        const counts = {
          queue: model.items.filter(
            ({ id }) =>
              !["sent", "dismissed"].includes(
                model.state.decisions[id]?.status,
              ),
          ).length,
        };
        return h("div", { class: "er" }, [
          h("style", css),
          h("div", { class: "er-wrap" }, [
            h("header", { class: "er-head" }, [
              mark(h),
              h("h1", "Engineering Radar"),
              h("span", { class: "er-meta" }, [
                model.day,
                h("span", { class: "er-clock" }, "08:45"),
              ]),
              h(
                "button",
                {
                  type: "button",
                  "aria-label": "Morning routine",
                  title: "Morning routine",
                  class: "er-gear",
                  "aria-pressed": page.value === "routine",
                  onClick: () =>
                    go(page.value === "routine" ? "today" : "routine"),
                },
                [h(ui.SituateIcon, { name: "settings" })],
              ),
            ]),
            h(
              "nav",
              { class: "er-nav", "aria-label": "Engineering Radar" },
              Object.entries(pages)
                .filter(([id]) => id !== "routine")
                .map(([id, [label, icon]]) =>
                  h(
                    "button",
                    {
                      type: "button",
                      key: id,
                      "aria-current": page.value === id ? "page" : null,
                      onClick: () => go(id),
                    },
                    [
                      h(ui.SituateIcon, { name: icon }),
                      label,
                      counts[id] > 0 && h("span", String(counts[id])),
                    ],
                  ),
                ),
            ),
            h(
              "div",
              {
                ref: start,
                tabindex: -1,
                class: "er-content",
                role: "region",
                "aria-label": pages[page.value][0],
              },
              Object.keys(selection).map((id) =>
                h("div", { key: id, hidden: page.value !== id }, [
                  h(views[id], {
                    model,
                    busy: busy.value,
                    selection: selection[id],
                    go,
                    save: run,
                    ...(id === "routine"
                      ? { reload, updated: updated.value }
                      : {}),
                  }),
                ]),
              ),
            ),
          ]),
          error.value &&
            h(
              ui.SituateErrorDialog,
              {
                open: true,
                message: error.value,
                onDismiss: () => {
                  error.value = "";
                },
              },
              {
                actions: () =>
                  h(
                    ui.SituateButton,
                    { onClick: reload },
                    () => "Reload records",
                  ),
              },
            ),
        ]);
      };
    },
  });
  return {
    views: [
      {
        id: "engineering-radar:main",
        title: () => "Engineering Radar",
        icon: "activity",
        component,
      },
    ],
  };
}
