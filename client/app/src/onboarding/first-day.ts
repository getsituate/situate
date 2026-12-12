import { invoke } from "@tauri-apps/api/core";
import { reactive, readonly, type InjectionKey } from "vue";
import { t } from "@situate/localization";

const stages = ["access", "overview", "plugins", "about", "complete"] as const;
export type FirstDayStage = (typeof stages)[number];
const firstStepOrder = [
  "workingMethod",
  "captureTask",
  "taskView",
  "notes",
  "theme",
  "email",
  "documents",
  "plugins",
] as const;
export type FirstStepChoice = (typeof firstStepOrder)[number];
export type FirstStep = Exclude<FirstStepChoice, "captureTask">;

export interface FirstDayRecord {
  stage: FirstDayStage;
  context: string;
  showSuggestions: boolean;
  started: Partial<Record<string, string>>;
  dismissed?: readonly string[];
}
export interface FirstDaySnapshot {
  record: FirstDayRecord | null;
  revision: string | null;
  verified?: boolean;
}
export type FirstDayAction =
  | { type: "verified" }
  | { type: "navigate"; stage: FirstDayStage }
  | { type: "context" | "complete"; context: string }
  | { type: "showSuggestions"; visible: boolean }
  | { type: "dismissSuggestion"; suggestion: FirstStepChoice };

export const startFirstStepKey: InjectionKey<
  (
    scope: string,
    sourceId: string,
    suggestion: FirstStepChoice,
  ) => Promise<void>
> = Symbol("startFirstStep");

function object(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}
function snapshot(value: unknown): FirstDaySnapshot {
  if (object(value)) {
    const { record, revision, verified } = value;
    if (
      (revision !== null && typeof revision !== "string") ||
      (verified !== undefined && typeof verified !== "boolean")
    )
      throw new Error("firstSteps.readFailed");
    const metadata = {
      revision,
      ...(verified === undefined ? {} : { verified }),
    };
    if (record === null) return { record, ...metadata };
    if (
      object(record) &&
      stages.some((stage) => stage === record.stage) &&
      typeof record.context === "string" &&
      typeof record.showSuggestions === "boolean" &&
      (record.dismissed === undefined ||
        (Array.isArray(record.dismissed) &&
          record.dismissed.every((id) => typeof id === "string"))) &&
      object(record.started) &&
      Object.values(record.started).every(
        (id) => typeof id === "string" && id.length > 0,
      )
    )
      return { record: record as unknown as FirstDayRecord, ...metadata };
  }
  throw new Error("firstSteps.readFailed");
}

function createWorkspaceState() {
  const state = reactive({
    snapshot: undefined as FirstDaySnapshot | undefined,
    desiredVisibility: undefined as boolean | undefined,
    dismissing: new Set<FirstStepChoice>(),
    starting: false,
  });
  return {
    state,
    view: readonly(state),
    needsRead: false,
    queue: Promise.resolve() as Promise<unknown>,
    loading: undefined as Promise<FirstDaySnapshot> | undefined,
    probingTasks: undefined as
      { revision: number; result: Promise<boolean | null> } | undefined,
    visibilityWrite: undefined as Promise<void> | undefined,
  };
}
const workspaces = new Map<string, ReturnType<typeof createWorkspaceState>>();
function workspace(scope: string) {
  let owner = workspaces.get(scope);
  if (!owner) {
    owner = createWorkspaceState();
    workspaces.set(scope, owner);
  }
  return owner;
}
export function firstDayState(scope: string) {
  return workspace(scope).view;
}
export function firstDayHasTasks(
  scope: string,
  revision = 0,
): Promise<boolean | null> {
  const owner = workspace(scope);
  if (owner.probingTasks?.revision === revision)
    return owner.probingTasks.result;
  const result = invoke<unknown>("first_day_has_tasks", { scope })
    .then(
      (result) => (typeof result === "boolean" ? result : null),
      () => null,
    )
    .finally(() => {
      if (owner.probingTasks?.result === result) owner.probingTasks = undefined;
    });
  owner.probingTasks = { revision, result };
  return result;
}

export function closeFirstDay(retained: readonly string[]) {
  for (const scope of workspaces.keys())
    if (!retained.includes(scope)) workspaces.delete(scope);
}
function serial<T>(
  scope: string,
  run: (owner: ReturnType<typeof workspace>) => Promise<T>,
) {
  const owner = workspace(scope);
  const task = owner.queue
    .catch(() => undefined)
    .then(() => {
      if (workspaces.get(scope) !== owner)
        throw new Error("layoutHost.workspaceUnavailable");
      return run(owner);
    });
  owner.queue = task;
  return task;
}
async function read(scope: string, owner: ReturnType<typeof workspace>) {
  if (workspaces.get(scope) !== owner)
    throw new Error("layoutHost.workspaceUnavailable");
  const result = snapshot(await invoke("first_day_load", { scope }));
  owner.state.snapshot = result;
  owner.needsRead = false;
  return result;
}
export function loadFirstDay(scope: string): Promise<FirstDaySnapshot> {
  const owner = workspace(scope);
  if (owner.loading) return owner.loading;
  owner.loading = serial(scope, () => read(scope, owner)).finally(() => {
    owner.loading = undefined;
  });
  return owner.loading;
}
export async function ensureFirstDayLoaded(scope: string) {
  return workspace(scope).state.snapshot ?? loadFirstDay(scope);
}
async function write(
  scope: string,
  owner: ReturnType<typeof workspace>,
  expectedRevision: string | null,
  action: FirstDayAction,
) {
  try {
    const result = snapshot(
      await invoke("first_day_update", { scope, expectedRevision, action }),
    );
    owner.state.snapshot = result;
    owner.needsRead = false;
    return result;
  } catch (error) {
    owner.needsRead = true;
    await read(scope, owner).catch(() => undefined);
    throw error;
  }
}
export function updateFirstDay(
  scope: string,
  expectedRevision: string | null,
  action: FirstDayAction,
) {
  return serial(scope, (owner) =>
    write(scope, owner, expectedRevision, action),
  );
}
// Opening Settings or starting a chat can move the setup text into its own file and advance the revision.
function suggestionProgress(
  scope: string,
  owner: ReturnType<typeof workspace>,
) {
  return owner.needsRead || owner.state.snapshot?.record?.context
    ? read(scope, owner)
    : owner.state.snapshot;
}
export function setFirstStepsVisible(
  scope: string,
  visible: boolean,
): Promise<void> {
  const owner = workspace(scope);
  owner.state.desiredVisibility = visible;
  if (owner.visibilityWrite) return owner.visibilityWrite;
  const drain = async () => {
    while (owner.state.desiredVisibility !== undefined) {
      const target = owner.state.desiredVisibility;
      try {
        await serial(scope, async () => {
          const current = await suggestionProgress(scope, owner);
          if (current?.record?.stage !== "complete")
            throw new Error("firstSteps.visibilityFailed");
          if (current.record.showSuggestions !== target)
            await write(scope, owner, current.revision, {
              type: "showSuggestions",
              visible: target,
            });
        });
      } catch (error) {
        if (
          owner.state.desiredVisibility === target &&
          (owner.needsRead ||
            owner.state.snapshot?.record?.showSuggestions !== target)
        )
          throw error;
      }
      if (owner.state.desiredVisibility === target) return;
      if (workspaces.get(scope) !== owner) return;
    }
  };
  owner.visibilityWrite = drain().finally(() => {
    owner.state.desiredVisibility = undefined;
    owner.visibilityWrite = undefined;
  });
  return owner.visibilityWrite;
}

export async function dismissFirstStep(
  scope: string,
  suggestion: FirstStepChoice,
) {
  const owner = workspace(scope);
  if (owner.state.dismissing.has(suggestion)) return;
  owner.state.dismissing.add(suggestion);
  try {
    await serial(scope, async () => {
      const current = await suggestionProgress(scope, owner);
      if (current?.record?.stage !== "complete")
        throw new Error("firstSteps.dismissFailed");
      if (firstStepHandled(current.record, suggestion)) return;
      try {
        const updated = await write(scope, owner, current.revision, {
          type: "dismissSuggestion",
          suggestion,
        });
        if (!firstStepHandled(updated.record, suggestion))
          throw new Error("firstSteps.dismissFailed");
      } catch {
        if (
          owner.needsRead ||
          !firstStepHandled(owner.state.snapshot?.record, suggestion)
        )
          throw new Error("firstSteps.dismissFailed");
      }
    });
  } finally {
    owner.state.dismissing.delete(suggestion);
  }
}

export function startFirstStep(
  scope: string,
  suggestion: FirstStep,
  reviewWorkingMethod = false,
  expectedRevision?: string,
) {
  const owner = workspace(scope);
  if (owner.state.starting) return Promise.resolve(undefined);
  owner.state.starting = true;
  const { title, prompt } = firstStepCopy(suggestion, reviewWorkingMethod);
  return serial(scope, async () => {
    const current = owner.needsRead
      ? await read(scope, owner)
      : owner.state.snapshot;
    const record = current?.record;
    if (record?.stage !== "complete" || !record.showSuggestions) return;
    if (record.started[suggestion]) return record.started[suggestion];
    if (record.dismissed?.includes(suggestion)) return;
    try {
      const result: unknown = await invoke("first_day_start_suggestion", {
        scope,
        suggestion,
        title,
        prompt,
        ...(expectedRevision ? { expectedRevision } : {}),
      });
      if (
        !object(result) ||
        typeof result.conversationId !== "string" ||
        !result.conversationId
      )
        throw new Error("firstSteps.startFailed");
      const updated = snapshot(result.snapshot);
      if (updated.record?.started[suggestion] !== result.conversationId)
        throw new Error("firstSteps.startFailed");
      owner.state.snapshot = updated;
      return result.conversationId;
    } catch (error) {
      owner.needsRead = true;
      const result = await read(scope, owner).catch(() => undefined);
      const id = result?.record?.started[suggestion];
      if (id) return id;
      throw error;
    }
  }).finally(() => {
    owner.state.starting = false;
  });
}

export function firstStepCopy(
  suggestion: FirstStep,
  reviewWorkingMethod = false,
) {
  switch (suggestion) {
    case "workingMethod":
      return {
        title: t("firstSteps.method.documentTitle"),
        prompt: t(
          reviewWorkingMethod
            ? "firstSteps.method.reviewPrompt"
            : "firstSteps.method.prompt",
        ),
      };
    case "taskView":
      return {
        title: t("firstSteps.taskView.label"),
        prompt: t("firstSteps.taskView.prompt"),
      };
    case "plugins":
      return {
        title: t("firstSteps.plugins.label"),
        prompt: t("firstSteps.plugins.prompt"),
      };
    case "theme":
      return {
        title: t("firstSteps.theme.label"),
        prompt: t("firstSteps.theme.prompt"),
      };
    case "email":
      return {
        title: t("firstSteps.email.label"),
        prompt: t("firstSteps.email.prompt"),
      };
    case "documents":
      return {
        title: t("firstSteps.documents.label"),
        prompt: t("firstSteps.documents.prompt"),
      };
    case "notes":
      return {
        title: t("firstSteps.notes.label"),
        prompt: t("firstSteps.notes.prompt"),
      };
  }
}

function firstStepHandled(
  record: FirstDayRecord | null | undefined,
  suggestion: FirstStepChoice,
) {
  return !!(
    record?.started[suggestion] || record?.dismissed?.includes(suggestion)
  );
}

export function remainingFirstSteps(
  record: FirstDayRecord | null | undefined,
  hasTasks: boolean | null,
): FirstStepChoice[] {
  if (record?.stage !== "complete") return [];
  return firstStepOrder.filter((id) => {
    if (firstStepHandled(record, id)) return false;
    if (id === "captureTask")
      return hasTasks === false && !record.started.taskView;
    return id !== "taskView" || hasTasks === true;
  });
}

export function recommendedFirstSteps(
  eligible: readonly FirstStepChoice[],
  hasTasks: boolean | null,
): readonly FirstStepChoice[] {
  const next = eligible[0];
  if (!next) return [];
  if (next === "workingMethod")
    return eligible.filter((id) => id === "workingMethod" || id === "notes");

  const parallel: readonly FirstStepChoice[] = [
    "captureTask",
    "notes",
    "theme",
  ];
  if (hasTasks !== false || !parallel.includes(next)) return [next];
  return eligible.filter((id) => parallel.includes(id));
}

export function firstStepLabel(suggestion: FirstStepChoice): string {
  if (suggestion === "workingMethod") return t("firstSteps.method.label");
  if (suggestion === "captureTask") return t("firstSteps.captureTask.label");
  return firstStepCopy(suggestion).title;
}
