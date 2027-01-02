const kinds = {
  review: { icon: "code", label: "Suggested comment", source: "GitHub" },
  slack: { icon: "chat", label: "Slack reply", source: "Slack" },
  email: { label: "Email reply", source: "Email" },
};

const portraits = new Map([
  [
    "Sarah Chen",
    {
      ink: "accent",
      shape: "M2 2h2v1h1v1h1v1h4V4h1V3h1V2h2v10h-2v1H4v-1H2z",
      detail: "M3 4h1v1H3zM12 4h1v1h-1zM7 10h2v1H7z",
    },
  ],
  [
    "Ben Walsh",
    {
      ink: "green",
      shape: "M7 3h2v2h3v1h1v2h2v3h-2v1h-1v1H4v-1H3v-1H1V8h2V6h1V5h3z",
      detail: "M6 2h4v2H6zM6 11h4v1H6z",
    },
  ],
  [
    "Lisa Morgan",
    {
      ink: "amber",
      shape: "M2 6h12v2h-1v3h-1v2h-1v1H5v-1H4v-2H3V8H2z",
      detail: "M3 2h3v1h1v1h1V3h1V2h1V1h3v2h-1v1h-2v1H9v1H7V5H5V4H3z",
      trim: "green",
    },
  ],
  [
    "Mina Ortiz",
    {
      ink: "ink",
      shape: "M5 3h6v1h2v2h1v7h-2v-2h-1v3H9v-3H7v3H5v-3H4v2H2V6h1V4h2z",
      detail: "M4 5h2v1H4zM3 9h1v1H3zM12 9h1v1h-1z",
    },
  ],
  [
    "Eli Park",
    {
      ink: "green",
      shape: "M3 2h9v1h1v1h1v10H2V2z",
      detail: "M5 2h6v3H5zM4 12h8v2H4z",
    },
  ],
]);

function diffLines(diff) {
  if (!diff) return [];
  return diff.split(/\r?\n/).map((line) => {
    const sign = /^[- +]/.test(line) ? line[0] : "";
    const parts = line
      .slice(sign.length)
      .split(/("[^"]*"|'[^']*'|\b(?:const|let|return)\b|\b\w+(?=\())/);
    const tokens = parts.map((text, index) => {
      if (index % 2 === 0) return { text };
      if (/^["']/.test(text)) return { text, tone: "er-queue-string" };
      if (parts[index + 1].startsWith("("))
        return { text, tone: "er-queue-call" };
      return { text, tone: "er-queue-keyword" };
    });
    return { sign, tokens };
  });
}

export function queue({ vue, ui }) {
  function SenderAvatar({ person }) {
    const portrait = portraits.get(person);
    const attrs = { class: "er-queue-avatar", "aria-hidden": "true" };
    if (!portrait) return vue.h("span", attrs, person?.[0]);
    return vue.h(
      "svg",
      {
        ...attrs,
        viewBox: "0 0 16 16",
        "shape-rendering": "crispEdges",
        fill: `var(--er-${portrait.ink})`,
      },
      [
        vue.h("path", { d: portrait.shape }),
        vue.h("path", {
          d: portrait.detail,
          fill: `var(--er-${portrait.trim ?? "warm"})`,
        }),
        vue.h("path", {
          d: "M5 7h2v3H5zM9 7h2v3H9z",
          fill: "var(--er-surface)",
        }),
      ],
    );
  }

  return vue.defineComponent({
    props: {
      model: Object,
      selection: String,
      busy: Boolean,
      go: Function,
      save: Function,
      edits: Map,
      finishDrafts: Function,
    },
    components: {
      SenderAvatar,
      SituateTextarea: ui.SituateTextarea,
      SituateIcon: ui.SituateIcon,
    },
    setup(props) {
      const edits = props.edits;
      let closed = false;
      const editing = vue.ref("");
      const expanded = vue.ref(false);
      const picker = vue.ref(null);
      const heading = vue.ref(null);
      const editor = vue.ref(null);
      const saving = vue.ref("");
      const failed = vue.ref(false);
      const finalizing = vue.ref("");
      const locked = vue.computed(() => props.busy || Boolean(saving.value));
      let timer;

      function complete(id) {
        return ["sent", "dismissed"].includes(
          props.model.state.decisions[id]?.status,
        );
      }
      function row(item) {
        const decision = props.model.state.decisions[item.id];
        const status = decision?.status;
        const done = complete(item.id);
        const saved = decision?.text ?? item.draft;
        const text = done ? saved : (edits.get(item.id) ?? saved);
        const review = item.kind === "review";
        let note = status === "draft" ? "Draft saved" : "";
        if (status === "sent") note = review ? "Posted" : "Sent";
        if (status === "dismissed") note = "Dismissed";
        if (!done && edits.has(item.id)) note = "Unsaved changes";
        if (saving.value === item.id) note = "Saving…";
        return {
          ...item,
          action: review ? "Post comment" : "Send reply",
          label:
            review && status === "sent" ? "Comment" : kinds[item.kind].label,
          text,
          done,
          note,
          unsaved: done ? edits.get(item.id) : undefined,
        };
      }
      const rows = vue.computed(() =>
        props.model.items.map(row).sort((a, b) => a.priority - b.priority),
      );
      const pending = vue.computed(() =>
        rows.value.filter((item) => !item.done),
      );
      const initial = pending.value[0]?.id;
      const current = vue.computed(
        () =>
          rows.value.find((item) => item.id === (props.selection || initial)) ??
          rows.value[0],
      );

      const lines = vue.computed(() => diffLines(current.value?.diff));

      function togglePicker() {
        expanded.value = !expanded.value;
        picker.value?.focus();
      }
      function closePicker(event) {
        if (!expanded.value) return;
        event.stopPropagation();
        expanded.value = false;
        picker.value?.focus();
      }
      function choose(id) {
        expanded.value = false;
        props.go("queue", id);
        vue.nextTick(() => heading.value?.focus());
      }
      function toggleEdit() {
        editing.value = editing.value ? "" : current.value.id;
        if (editing.value) vue.nextTick(() => editor.value?.focus());
        else flush();
      }
      function edit(text) {
        edits.set(current.value.id, text);
        globalThis.clearTimeout(timer);
        timer = globalThis.setTimeout(flush, 450);
      }
      async function persist(id, status, text) {
        saving.value = id;
        try {
          const ok = await props.save({
            decisions: {
              ...props.model.state.decisions,
              [id]: { status, text },
            },
          });
          if (!ok) {
            failed.value = edits.size > 0;
            return false;
          }
          if (edits.get(id) === text) edits.delete(id);
          if (!edits.size) failed.value = false;
          return true;
        } finally {
          saving.value = "";
        }
      }
      // A newer edit can arrive while a revision is being written. Always take
      // the next value from the live map, never from an earlier save request.
      async function flush() {
        globalThis.clearTimeout(timer);
        if (failed.value) return;
        while (edits.size) {
          if (closed || locked.value) return;
          const draft = [...edits].find(([id]) => !complete(id));
          if (!draft) return;
          const [id, text] = draft;
          if (!(await persist(id, "draft", text))) return;
        }
      }
      function retry() {
        failed.value = false;
        return flush();
      }
      async function decide(status) {
        const { id, done, unsaved } = current.value;
        const text = unsaved ?? current.value.text;
        if (
          locked.value ||
          (done && status !== "draft") ||
          (status === "sent" && !text.trim())
        )
          return;
        finalizing.value = id;
        try {
          if (!(await persist(id, status, text))) return;
        } finally {
          finalizing.value = "";
        }
        if (editing.value === id) editing.value = "";
        await vue.nextTick();
        if (current.value?.id === id) heading.value?.focus();
      }
      vue.watch(
        () => current.value?.id,
        () => {
          editing.value = "";
          flush();
        },
      );
      vue.watch(locked, (busy) => {
        if (busy) return;
        if (!edits.size) failed.value = false;
        else flush();
      });
      vue.onBeforeUnmount(() => {
        globalThis.clearTimeout(timer);
        closed = true;
        if (edits.size) return props.finishDrafts(failed.value);
      });
      return {
        kinds,
        rows,
        pending,
        current,
        lines,
        expanded,
        picker,
        heading,
        editor,
        locked,
        editing,
        failed,
        finalizing,
        togglePicker,
        closePicker,
        choose,
        toggleEdit,
        edit,
        decide,
        retry,
      };
    },
    render: vue.compile(`
      <section class="er-queue">
        <p v-if="!current">Nothing to review.</p>
        <div v-else class="er-queue-layout">
          <nav aria-label="Inbox" @keydown.esc="closePicker">
            <button ref="picker" type="button" class="er-queue-picker er-secondary" :aria-expanded="expanded" @click="togglePicker">
              Inbox · {{ rows.indexOf(current) + 1 }} of {{ rows.length }} <SituateIcon name="chevron" />
            </button>
            <ol :class="{ 'er-queue-expanded': expanded }">
              <li v-for="item in rows" :key="item.id">
                <button type="button" class="er-queue-row" :aria-current="item.id === current.id || undefined" @click="choose(item.id)">
                  <SenderAvatar :person="item.person" />
                  <span class="er-queue-sender">
                    <strong>{{ item.person }}</strong>
                    <span v-if="item.done" class="er-queue-check" role="img" :aria-label="item.note" :title="item.note"><SituateIcon name="check" /></span>
                    <span class="er-queue-channel" role="img" :aria-label="kinds[item.kind].source">
                      <svg v-if="item.kind === 'email'" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="m4 7 8 6 8-6"/></svg>
                      <SituateIcon v-else :name="kinds[item.kind].icon" />
                    </span>
                  </span>
                  <span class="er-meta">{{ item.title }}</span>
                </button>
              </li>
            </ol>
          </nav>
          <article :key="current.id" class="er-queue-detail er-panel er-stack">
            <header>
              <div class="er-queue-from">
                <SenderAvatar :person="current.person" />
                <strong>{{ current.person }}</strong>
                <span class="er-meta">{{ current.source }}</span>
              </div>
              <h2 ref="heading" tabindex="-1">{{ current.title }}</h2>
            </header>
            <section class="er-queue-compose">
              <div class="er-queue-bar">
                <strong>{{ current.label }}</strong>
                <span class="er-meta" role="status" :class="{ 'er-queue-complete': current.done }">{{ current.note }}</span>
              </div>
              <SituateTextarea v-if="editing === current.id && !current.done" ref="editor" appearance="plain" rows="6"
                :readonly="finalizing === current.id" :aria-label="current.label" :model-value="current.text" @update:model-value="edit" />
              <p v-else class="er-queue-body">{{ current.text || 'Empty draft' }}</p>
            </section>
            <figure v-if="lines.length">
              <figcaption>
                <svg viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-linejoin="round">
                  <path d="M3 1.5h6l4 4v9H3z"/><path d="M9 1.5v4h4"/>
                  <path d="M5 8h6M5 11h4" stroke="var(--er-warm)" stroke-width="1.5"/>
                </svg>
                {{ current.location }}
              </figcaption>
              <pre><code v-for="(line,index) in lines" :key="index"
                :class="{ 'er-queue-plus': line.sign === '+', 'er-queue-minus': line.sign === '-' }"
              ><span class="er-queue-sign">{{ line.sign }}</span><span><span
                v-for="(token,i) in line.tokens" :key="i" :class="token.tone"
              >{{ token.text }}</span></span></code></pre>
            </figure>
            <blockquote v-else-if="current.kind !== 'review'" class="er-queue-message">
              <svg viewBox="0 0 16 12" aria-hidden="true" fill="currentColor"><path d="M1 4h1V2h2V1h3v2H5v2h2v6H1zM9 4h1V2h2V1h3v2h-2v2h2v6H9z"/></svg>
              <p class="er-queue-body">{{ current.body }}</p>
            </blockquote>
            <section v-if="current.unsaved !== undefined" class="er-queue-compose">
              <strong>Unsaved draft from this view</strong>
              <p class="er-queue-body">{{ current.unsaved || 'Empty draft' }}</p>
            </section>
            <div class="er-queue-actions">
              <template v-if="current.done">
                <button v-if="pending.length" type="button" class="er-action" @click="choose(pending[0].id)">Next pending</button>
                <button type="button" class="er-secondary" :disabled="locked" @click="decide('draft')">{{ current.unsaved === undefined ? 'Restore draft' : 'Restore unsaved draft' }}</button>
              </template>
              <template v-else>
                <button type="button" class="er-action" :disabled="locked || !current.text.trim()" @click="decide('sent')">
                  {{ current.action }}
                </button>
                <button type="button" class="er-secondary" :disabled="finalizing === current.id" @click="toggleEdit">{{ editing === current.id ? 'Done' : 'Edit' }}</button>
                <button type="button" class="er-link" :disabled="locked" @click="decide('dismissed')">Dismiss</button>
              </template>
              <button v-if="failed && !current.done" type="button" class="er-link" :disabled="locked" @click="retry">Retry saving edits</button>
            </div>
            <footer v-if="current.kind === 'review' || current.evidence.length">
              <details v-if="current.kind === 'review'"><summary>Pull request details</summary><p>{{ current.body }}</p></details>
              <details v-if="current.evidence.length">
                <summary>View sources</summary>
                <dl><template v-for="(entry,index) in current.evidence" :key="index">
                  <dt>{{ entry.label }}</dt><dd class="er-queue-body">{{ entry.text }}</dd>
                </template></dl>
              </details>
            </footer>
          </article>
        </div>
      </section>
    `),
  });
}

export const css = `
.er-queue-layout { display: grid; grid-template-columns: clamp(216px, 30%, 290px) minmax(0, 1fr); gap: clamp(16px, 2.4cqi, 26px); align-items: start }
.er-queue button { white-space: normal; overflow-wrap: anywhere }
.er-queue button.er-queue-picker { display: none }
.er-queue ol { list-style: none; padding: 0 }
.er-queue li + li { border-top: 1px solid var(--er-line) }
.er-queue button.er-queue-row {
  display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 3px 10px; align-items: start;
  width: 100%; padding: 14px 12px 14px 10px; border-inline-start: 3px solid transparent;
  border-radius: 6px; text-align: start; font-size: 14px; line-height: 1.4;
}
.er-queue-avatar { display: block; width: 32px; height: 32px; border-radius: 6px; background: var(--er-surface); text-align: center; font: 600 14px/32px var(--er-mono) }
.er-queue-row .er-queue-avatar { grid-row: span 2; margin-top: 1px }
.er-queue-sender { display: flex; align-items: center; gap: 5px }
.er-queue-sender svg { display: block; width: 16px; height: 16px }
.er-queue-channel { margin-inline-start: auto; color: var(--er-muted) }
.er-queue-check { color: var(--er-green) }
.er-queue-check svg { stroke-width: 2.5 }
.er-queue-row .er-meta { font-size: 13px; text-wrap: pretty }
.er-queue button.er-queue-row:hover { background: var(--er-surface) }
.er-queue-row:hover strong, .er-queue summary:hover { text-decoration: underline; text-underline-offset: 3px }
.er-queue button.er-queue-row[aria-current] { border-color: var(--er-accent); background: var(--er-tint); color: var(--er-accent) }
.er-queue-row[aria-current] :is(.er-meta,.er-queue-channel) { color: var(--er-ink) }
.er-queue-detail { line-height: 1.55 }
.er-queue-from, .er-queue-bar, .er-queue-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 10px; font-size: 14px }
.er-queue-from .er-meta { margin-inline-start: auto; font-family: var(--er-mono); font-variant-numeric: tabular-nums }
.er-queue-detail h2 { margin-top: 8px; font-size: clamp(19px, 2.6cqi, 22px); line-height: 1.25; letter-spacing: -.025em; text-wrap: pretty }
.er-queue-detail h2:focus-visible { outline: 2px solid var(--er-accent); outline-offset: 3px; border-radius: 3px }
.er-queue-body { white-space: pre-wrap; overflow-wrap: anywhere }
.er-queue-compose { display: grid; grid-template-columns: minmax(0, 1fr); gap: 5px; border-inline-start: 2px solid var(--er-warm); padding-inline-start: clamp(10px, 1.6cqi, 16px) }
.er-queue-bar { color: var(--er-accent); justify-content: space-between }
.er-queue-bar .er-queue-complete { color: var(--er-green); font-weight: 650 }
.er-queue-compose .er-queue-body {
  line-height: 1.65;
  background: linear-gradient(transparent calc(100% - 1px), color-mix(in srgb, var(--er-line) 48%, transparent) 0) 0 0 / 100% 1lh;
}
.er-queue textarea {
  width: 100%; min-width: 0; resize: vertical; field-sizing: content; min-height: 8em;
  font: inherit; color: inherit; background: var(--er-surface); border: 1px solid var(--er-muted); border-radius: 6px; padding: 10px;
}
.er-queue-message { display: grid; grid-template-columns: 16px minmax(0, 1fr); gap: 10px; color: var(--er-muted); font-size: 14px }
.er-queue-message svg { width: 16px; height: 12px; margin-top: 4px; color: var(--er-amber) }
.er-queue figure { margin: 0; min-width: 0; border: 1px solid var(--er-line); border-radius: 7px; overflow: hidden }
.er-queue figcaption, .er-queue code { font: clamp(12px, 1.8cqi, 14px)/1.65 var(--er-mono) }
.er-queue figcaption { display: flex; align-items: center; gap: 8px; border-bottom: 1px solid var(--er-line); padding: 6px 10px; font-weight: 600; background: var(--er-paper) }
.er-queue figcaption svg { width: 16px; height: 16px; flex: none; color: var(--er-muted) }
.er-queue pre { white-space: pre-wrap; overflow-wrap: anywhere; tab-size: 2; font-variant-ligatures: none }
.er-queue pre code { display: grid; grid-template-columns: 2.4em minmax(0, 1fr); min-height: 1lh; padding-inline-end: 8px }
.er-queue code:first-child { padding-top: 6px }
.er-queue code:last-child { padding-bottom: 6px }
.er-queue-sign { text-align: center; font-weight: 700; border-inline-end: 1px solid var(--er-line); margin-inline-end: .4em }
.er-queue-plus { background: color-mix(in srgb, var(--er-green) 6%, var(--er-surface)) }
.er-queue-minus { background: color-mix(in srgb, var(--er-warm) 12%, var(--er-surface)) }
.er-queue-plus .er-queue-sign, .er-queue-call { color: var(--er-green) }
.er-queue-minus .er-queue-sign, .er-queue-string { color: var(--er-amber) }
.er-queue-keyword { color: var(--er-accent); font-weight: 600 }
.er-queue-actions button { min-height: 42px }
.er-queue-actions .er-link { margin-inline-start: auto }
.er-queue footer { display: flex; flex-wrap: wrap; gap: 0 22px; border-top: 1px solid var(--er-line); font-size: 14px }
.er-queue details[open] { width: 100% }
.er-queue summary { padding: 10px 0; color: var(--er-accent); font-weight: 600; cursor: pointer }
.er-queue dt { font-weight: 600 }
.er-queue dd { margin: 2px 0 10px }
@container er (max-width: 700px) {
  .er-queue-layout { grid-template-columns: minmax(0, 1fr); gap: 12px }
  .er-queue button.er-queue-picker { display: flex; width: 100%; min-height: 44px; align-items: center; justify-content: space-between; font-variant-numeric: tabular-nums }
  .er-queue-picker[aria-expanded=true] svg { transform: rotate(180deg) }
  .er-queue ol:not(.er-queue-expanded) { display: none }
  .er-queue ol { margin-top: 8px }
  .er-queue textarea { font-size: 16px }
  .er-queue-actions button, .er-queue summary { min-height: 44px }
}
@container er (max-width: 420px) {
  .er-queue-from { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 0 8px }
  .er-queue-from .er-queue-avatar { grid-row: span 2 }
  .er-queue-from .er-meta { margin-inline-start: 0; font-size: 12px }
  .er-queue-actions :is(.er-action,.er-secondary) { padding-inline: 10px }
  .er-queue footer { column-gap: 14px }
}
`;
