import { ref, shallowRef } from "vue";
import { loadFirstDay, updateFirstDay } from "./first-day";

const exampleStages = ["overview", "plugins"] as const;

export function exampleTarget(
  stage: string | undefined,
  action: "next" | "back" | "skip",
) {
  if (stage === "about" && action === "back") return exampleStages.at(-1);
  const index = exampleStages.findIndex((example) => example === stage);
  if (index < 0) return;
  if (action === "back")
    return index === 0 ? "access" : exampleStages[index - 1];
  if (action === "skip") return "about";
  return exampleStages[index + 1] ?? "about";
}

type Snapshot = Awaited<ReturnType<typeof loadFirstDay>>;
type Action = Parameters<typeof updateFirstDay>[2];

export function firstDaySetupSession(
  scope: string,
  report: (error: unknown) => void,
) {
  const snapshot = shallowRef<Snapshot>();
  const context = ref("");
  const contextConflict = ref(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> | undefined;
  let active = true;

  async function load(replaceContext = false) {
    const next = await loadFirstDay(scope);
    if (!active) return;
    if (!next.record) throw new Error("native.onboarding.storage.invalid");
    if (
      replaceContext ||
      !snapshot.value ||
      context.value === snapshot.value.record?.context
    )
      context.value = next.record.context;
    snapshot.value = next;
    contextConflict.value = false;
  }

  async function update(action: Action) {
    const previous = snapshot.value;
    if (!previous?.record) throw new Error("native.onboarding.storage.invalid");
    try {
      const next = await updateFirstDay(scope, previous.revision, action);
      if (active) {
        snapshot.value = next;
        contextConflict.value = false;
      }
      return next;
    } catch (error) {
      // Rebase a retry only if it cannot replace a different saved description.
      const current = await loadFirstDay(scope).catch(() => undefined);
      if (
        active &&
        current?.record &&
        (current.record.context === previous.record.context ||
          ((action.type === "context" || action.type === "complete") &&
            current.record.context === action.context))
      ) {
        snapshot.value = current;
        contextConflict.value = false;
      } else if (active && current?.record) {
        contextConflict.value = true;
      }
      throw error;
    }
  }

  function flush(): Promise<void> {
    clearTimeout(timer);
    return (saving ??= (async () => {
      for (;;) {
        const record = snapshot.value?.record;
        if (
          !active ||
          record?.stage !== "about" ||
          context.value === record.context
        )
          return;
        const submitted = context.value;
        const next = await update({ type: "context", context: submitted });
        if (active && next.record && context.value === submitted)
          context.value = next.record.context;
      }
    })().finally(() => {
      saving = undefined;
    }));
  }

  function patch(value: string) {
    context.value = value;
    clearTimeout(timer);
    timer = setTimeout(() => void flush().catch(report), 200);
  }

  return {
    snapshot,
    context,
    contextConflict,
    load,
    flush,
    patch,
    update,
    dispose() {
      active = false;
      clearTimeout(timer);
    },
  };
}
