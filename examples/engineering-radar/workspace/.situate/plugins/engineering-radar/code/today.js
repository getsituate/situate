import { lookout } from "./lookout.js";

const start = 8 * 60 + 45;
const end = 17 * 60;
const lunch = { type: "lunch", start: 12 * 60, end: 13 * 60 };

function minutes(time) {
  const [hours, mins] = time.split(":").map(Number);
  return hours * 60 + mins;
}

function clock(time) {
  return [Math.floor(time / 60), time % 60]
    .map((n) => String(n).padStart(2, "0"))
    .join(":");
}

const duration = (mins) => {
  if (mins < 60) return `${mins} min`;
  const hours = `${Math.floor(mins / 60)}h`;
  return mins % 60 ? `${hours} ${mins % 60}m` : hours;
};

const copy = {
  noGap: "No opening long enough",
  noFocus: (mins) => `No ${duration(mins)} focus window left`,
  buffer: "Would use the buffer",
};

export function plan({ items, tickets, meetings, state }) {
  const blocks = meetings
    .map((entry) => ({
      type: "meeting",
      start: Math.max(start, minutes(entry.start)),
      end: Math.min(end, minutes(entry.end)),
      entry,
    }))
    .filter((block) => block.end > block.start);
  blocks.push({ ...lunch });
  const byTime = (a, b) => a.start - b.start;
  const gaps = [];
  let cursor = start;
  for (const block of blocks.sort(byTime)) {
    if (cursor < block.start) gaps.push({ start: cursor, end: block.start });
    cursor = Math.max(cursor, block.end);
  }
  if (cursor < end) gaps.push({ start: cursor, end });

  const free = gaps.reduce((sum, gap) => sum + gap.end - gap.start, 0);
  const reserved = Math.ceil((free * state.buffer) / 100);
  const breakTime = lunch.end - lunch.start;
  const totals = {
    focus: 0,
    queue: 0,
    meeting: end - start - free - breakTime,
    lunch: breakTime,
    open: free,
  };
  const deferred = [];

  function place(type, entry) {
    // The window must qualify when work starts, even for a shorter ticket.
    const minimum = type === "focus" ? state.minFocus : 0;
    const needed = Math.max(entry.minutes, minimum);
    const gap = gaps.find((g) => g.end - g.start >= needed);
    if (!gap || entry.minutes > totals.open - reserved) {
      let reason = copy.buffer;
      if (!gap) {
        reason = minimum > entry.minutes ? copy.noFocus(minimum) : copy.noGap;
      }
      deferred.push({ type, entry, reason });
      return;
    }
    const until = gap.start + entry.minutes;
    blocks.push({ type, entry, start: gap.start, end: until });
    gap.start = until;
    totals[type] += entry.minutes;
    totals.open -= entry.minutes;
  }

  const queue = [...items].sort((a, b) => a.priority - b.priority);
  const firstReview =
    state.prioritizeReviews === false
      ? null
      : queue.find((item) => item.kind === "review");
  const pending = queue.filter((item) => {
    const status = state.decisions[item.id]?.status;
    return status !== "sent" && status !== "dismissed";
  });
  // Fit longer tickets first so a short one doesn't take the only long window.
  const work = [...tickets].sort((a, b) => b.minutes - a.minutes);
  if (pending.includes(firstReview)) place("queue", firstReview);
  for (const ticket of work) if (ticket.goal) place("focus", ticket);
  for (const item of pending) if (item !== firstReview) place("queue", item);
  for (const ticket of work) if (!ticket.goal) place("focus", ticket);
  for (const gap of gaps) {
    if (gap.start < gap.end) blocks.push({ type: "open", ...gap });
  }
  return { blocks: blocks.sort(byTime), totals, reserved, deferred };
}

const firstName = (entry) => entry.person.split(" ")[0];

function schedule(blocks, go) {
  const rows = [];
  for (const block of blocks) {
    const { type, entry } = block;
    if (type === "open") continue;
    const reply = type === "queue" && entry.kind !== "review";
    const last = rows.at(-1);
    if (reply && last?.reply && last.end === block.start) {
      last.label += ` and ${firstName(entry)}`;
      last.end = block.end;
      continue;
    }

    const label = type === "lunch" ? "Lunch" : entry.title;
    const row = { ...block, reply, label };
    if (type === "queue") {
      row.label = reply
        ? `Reply to ${firstName(entry)}`
        : (entry.headline ?? `Review ${firstName(entry)}’s changes`);
      row.open = () => go("queue", entry.id);
    } else if (type === "meeting") {
      row.open = () => go("meetings", entry.id);
    }
    rows.push(row);
  }
  return rows;
}

export function today({ vue, ui }) {
  const { h, ref } = vue;
  const arrow = () => h(ui.SituateIcon, { name: "forward" });
  const button = (style, onClick, children) =>
    h("button", { type: "button", class: style, onClick }, children);

  function lead(rows, decisions) {
    const next = rows.find((row) => row.open);
    const meeting = rows.find((row) => row.type === "meeting");
    const context = [];
    const standup = meeting?.entry.id === "daily" && meeting.start > start;
    const urgent = next?.type === "queue" && next.entry.priority === 1;
    if (standup && !urgent) {
      context.push(`Standup in ${duration(meeting.start - start)}.`);
    } else if (next?.type === "meeting") {
      context.push(`${next.label} starts at ${clock(next.start)}.`);
    }

    let action = "Open brief";
    if (next?.type === "queue") {
      const { entry, reply } = next;
      const name = firstName(entry);
      const draft = decisions[entry.id]?.text ?? entry.draft;
      action = reply ? "Open reply" : "Open review";
      if (reply) {
        context.push(
          draft?.trim()
            ? `A draft reply to ${name} is ready.`
            : `Reply to ${name}.`,
        );
      } else {
        context.push(
          urgent && standup
            ? `${name} needs your review before standup in ${meeting.start - start} minutes.`
            : `${next.label}.`,
        );
        if (draft?.trim()) context.push("Your draft comment is ready.");
      }
    }
    return h("header", [
      h("div", [
        h("h2", { class: "er-title" }, "Good morning, Alex."),
        context.length > 0 && h("p", context.join(" ")),
        next && button("er-action", next.open, [action, arrow()]),
      ]),
      lookout(h),
    ]);
  }

  function timeline(blocks) {
    const percent = (mins) => `${(mins * 100) / (end - start)}%`;
    const segments = blocks.map((block) =>
      h("i", {
        class: `er-today-${block.type}`,
        style: {
          left: percent(block.start - start),
          right: percent(end - block.end),
        },
      }),
    );
    return h("div", { class: "er-today-chart", "aria-hidden": "true" }, [
      h("div", { class: "er-today-strip" }, segments),
      h("div", { class: "er-today-scale er-meta" }, [
        clock(start),
        ...[11, 13, 15].map((hour) => {
          const left = percent(hour * 60 - start);
          return h("span", { style: { left } }, clock(hour * 60));
        }),
        clock(end),
      ]),
    ]);
  }

  function row({ type, entry, start, label, open }, alert) {
    const content = [
      h("time", { class: "er-meta" }, clock(start)),
      h("i", { class: `er-today-${type}`, "aria-hidden": "true" }),
      h("span", [
        label,
        alert && h("span", { class: "er-today-blocker" }, alert.title),
      ]),
    ];
    return h("li", { key: entry?.id ?? type }, [
      open
        ? button("er-today-row", open, [...content, arrow()])
        : h("div", { class: "er-today-row" }, content),
    ]);
  }

  function deferredList(deferred, go) {
    const items = deferred.map(({ type, entry }) =>
      h("li", { key: entry.id }, [
        type === "queue"
          ? button("er-link", () => go("queue", entry.id), entry.title)
          : entry.title,
      ]),
    );
    return h("details", [
      h("summary", `Deferred (${deferred.length})`),
      h("ul", { role: "list" }, items),
    ]);
  }

  return vue.defineComponent({
    props: {
      model: Object,
      selection: String,
      busy: Boolean,
      go: Function,
      save: Function,
    },
    setup(props) {
      const expanded = ref(false);
      return () => {
        const { blocks, deferred } = plan(props.model);
        const rows = schedule(blocks, props.go);
        const cutoff = rows.findIndex((r) => r.entry?.id === "refinement") + 1;
        const more = cutoff > 0 && cutoff < rows.length;
        const visible = more && !expanded.value ? rows.slice(0, cutoff) : rows;
        const alert = props.model.alerts?.[0];
        return h("section", { class: "er-today" }, [
          lead(rows, props.model.state.decisions),
          h("div", { class: "er-today-plan er-panel" }, [
            timeline(blocks),
            h(
              "ol",
              { role: "list", "aria-label": "Schedule" },
              visible.map((item) =>
                row(item, item.entry?.id === alert?.target ? alert : null),
              ),
            ),
            more &&
              h(
                "button",
                {
                  type: "button",
                  class: "er-link",
                  "aria-expanded": expanded.value,
                  onClick: () => {
                    expanded.value = !expanded.value;
                  },
                },
                expanded.value ? "Show less" : "Show full schedule",
              ),
            deferred.length > 0 && deferredList(deferred, props.go),
          ]),
        ]);
      };
    },
  });
}

export const css = `
.er-today { max-width: 860px; margin-inline: auto; font-variant-numeric: tabular-nums }
.er-today header { display: flex; align-items: center; justify-content: space-between; gap: 16px; padding: 6px 0 24px }
.er-today header div { max-width: 46ch }
.er-today header .er-title { font-size: clamp(26px, 4cqi, 35px) }
.er-today header p { margin-top: 9px; font-size: 16px; line-height: 1.55; text-wrap: pretty }
.er-today .er-action { display: inline-flex; gap: 12px; align-items: center; margin-top: 16px }
.er-lookout {
  --er-ridge: color-mix(in srgb, var(--er-accent) 24%, var(--situate-peach));
  --er-hill: color-mix(in srgb, var(--er-accent) 38%, var(--situate-peach));
  --er-forest: color-mix(in srgb, var(--er-accent) 40%, var(--er-ink));
  --er-lake: color-mix(in srgb, var(--situate-peach) 52%, var(--situate-note));
  width: 46%; flex: none; align-self: stretch; height: auto;
  background: linear-gradient(transparent, var(--situate-note) 50%, var(--situate-peach));
  mask-image: linear-gradient(to right, transparent, black 32%);
  border-radius: 0 12px 12px 0;
}
.er-today button, .er-today summary { min-height: 42px; white-space: normal; overflow-wrap: anywhere }
.er-today .situate-icon { width: 15px; height: 15px; flex: none }
.er-today .er-today-plan { padding: clamp(14px, 2.4cqi, 24px) clamp(12px, 3cqi, 28px) 6px }
.er-today-chart { margin-bottom: 12px }
.er-today-strip { position: relative; height: 13px; border-radius: 4px; overflow: hidden }
.er-today-strip i { position: absolute; height: 100%; border-right: 2px solid var(--er-surface) }
.er-today-strip i:last-child { border: none }
.er-today-focus { background: var(--er-green) }
.er-today-queue { background: var(--er-accent) }
.er-today-meeting { background: var(--er-ink) }
.er-today-lunch { background: repeating-linear-gradient(-45deg,var(--situate-peach) 0 3px,transparent 3px 6px) }
.er-today-open { background: var(--er-rule) }
.er-today .er-today-scale { display: flex; justify-content: space-between; position: relative; padding-top: 8px; font: 12px/1.4 var(--er-mono) }
.er-today-scale span { position: absolute; transform: translateX(-50%) }
.er-today :is(ol,ul) { list-style: none; padding: 0 }
.er-today ol { position: relative; --column: 4em; --gap: 14px; padding-block: 4px; border-block: 1px solid var(--er-rule) }
.er-today ol::before { content: ""; position: absolute; left: calc(var(--column) + var(--gap) + 4px); top: 26px; bottom: 26px; border-left: 1px dashed var(--er-line) }
.er-today-row { width: 100%; position: relative; display: grid; grid-template-columns: var(--column) 9px minmax(0,1fr) auto; align-items: center; gap: var(--gap); min-height: 42px; padding: 6px 0; text-align: left; border-radius: 6px; font-size: 15px }
.er-today-row time.er-meta { font: 13px/1.4 var(--er-mono); color: var(--er-muted) }
.er-today-row i { width: 9px; height: 9px; border-radius: 50%; box-shadow: 0 0 0 4px var(--er-surface) }
.er-today-row .er-today-lunch { background: var(--er-warm) }
.er-today-row .situate-icon { color: var(--er-muted) }
.er-today li:first-child .er-today-row > span { font-weight: 650 }
.er-today button.er-today-row:hover { color: var(--er-accent); background: var(--er-tint) }
.er-today .er-today-plan > .er-link { display: block; margin-inline: auto; font-size: 13px }
.er-today details { border-top: 1px solid var(--er-rule); font-size: 14px }
.er-today summary { cursor: pointer; color: var(--er-muted); padding: 11px 0; font-weight: 600 }
.er-today summary:hover { color: var(--er-ink) }
.er-today ul { padding: 0 0 12px 18px }
.er-today ul li { padding-bottom: 6px }
.er-today-blocker { display: inline-block; vertical-align: middle; margin-inline-start: 14px; padding: 2px 8px; border-radius: 6px; color: var(--er-amber); background: color-mix(in srgb, var(--er-warm) 15%, var(--er-surface)); font-size: 12px; font-weight: 600 }
@container er (max-width: 680px) {
  .er-today header { display: grid; grid-template-columns: minmax(0,1fr) min(41%,175px); gap: 0 6px; padding-block: 0 14px }
  .er-today header div { display: contents }
  .er-today header :is(h2,p) { grid-column: 1/-1 }
  .er-today header p { max-width: 48ch; font-size: 15px }
  .er-lookout { grid-column: 2; align-self: end; width: 100%; height: auto; border-radius: 6px }
  .er-today .er-action { align-self: end; margin-top: 20px; gap: 8px; padding-inline: 12px }
  .er-today ol { --column: 3.2em; --gap: 9px }
  .er-today-blocker { display: block; margin: 3px 0 0; width: fit-content }
}
@container er (max-width: 440px) {
  .er-today-scale span:not(:nth-child(2)) { display: none }
  .er-today-row { font-size: 14px }
  .er-today ol { --column: 3.4em }
}
`;
