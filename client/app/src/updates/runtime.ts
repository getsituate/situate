import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { computed, shallowReactive, shallowRef, watch } from "vue";

export type UpdatePhase =
  | "current"
  | "checking"
  | "downloading"
  | "ready"
  | "preparing"
  | "installing"
  | "check-failed"
  | "download-failed"
  | "install-failed"
  | "recovery-required";
export interface UpdateSnapshot {
  supported: boolean;
  installedVersion: string;
  phase: UpdatePhase;
  availableVersion: string | null;
  artifactId: string | null;
  downloadedBytes: number;
  totalBytes: number | null;
  lastSuccessfulCheck: number | null;
  error: string | null;
  runningActions: boolean;
  automaticInstall: boolean;
  preferenceConfirmed: boolean;
  preferenceRevision: number;
}
export const updates = shallowReactive<UpdateSnapshot>({
  supported: false,
  installedVersion: "",
  phase: "current",
  availableVersion: null,
  artifactId: null,
  downloadedBytes: 0,
  totalBytes: null,
  lastSuccessfulCheck: null,
  error: null,
  runningActions: false,
  automaticInstall: true,
  preferenceConfirmed: true,
  preferenceRevision: 0,
});
export const updateRequestError = shallowRef<unknown>(null);
export const updateRequestPending = shallowRef(false);
let generation = 0;
let revision = 0;
let stop: UnlistenFn | undefined;

const desired = shallowRef<boolean>();
export const automaticInstall = computed(
  () => desired.value ?? updates.automaticInstall,
);
export const preferenceFailed = shallowRef(false);
export const unconfirmedPreference = shallowRef<boolean>();

function applySnapshot(snapshot: UpdateSnapshot): void {
  if (snapshot.preferenceRevision >= updates.preferenceRevision)
    Object.assign(updates, snapshot);
}

function confirmPreference(snapshot: UpdateSnapshot): void {
  if (snapshot.preferenceRevision < updates.preferenceRevision) return;
  updates.preferenceRevision = snapshot.preferenceRevision;
  updates.automaticInstall = snapshot.automaticInstall;
  updates.preferenceConfirmed = snapshot.preferenceConfirmed;
}

export async function setAutomaticInstall(enabled: boolean): Promise<void> {
  if (!updates.supported) return;
  const writing = desired.value !== undefined;
  desired.value = enabled;
  if (writing) return;
  preferenceFailed.value = false;
  unconfirmedPreference.value = undefined;
  try {
    do {
      const target: boolean = desired.value;
      try {
        confirmPreference(
          await invoke<UpdateSnapshot>("updates_set_automatic_install", {
            enabled: target,
          }),
        );
      } catch {
        try {
          confirmPreference(await invoke<UpdateSnapshot>("updates_snapshot"));
        } catch {
          return reportUnconfirmed(desired.value);
        }
      }
      if (!updates.preferenceConfirmed) return reportUnconfirmed(desired.value);
      if (desired.value === target) {
        preferenceFailed.value = updates.automaticInstall !== target;
        return;
      }
    } while (desired.value !== updates.automaticInstall);
  } finally {
    desired.value = undefined;
  }
}

function reportUnconfirmed(target: boolean): void {
  unconfirmedPreference.value = target;
  preferenceFailed.value = true;
}

const blockers = 'dialog[open], [aria-modal="true"], [data-unsubmitted]';

export function automaticReady(): boolean {
  return (
    updates.supported &&
    updates.preferenceConfirmed &&
    automaticInstall.value &&
    desired.value === undefined &&
    !preferenceFailed.value &&
    unconfirmedPreference.value === undefined &&
    !document.querySelector(blockers)
  );
}

export function observeReturnActivity(idle: () => boolean): () => void {
  return watch(
    () => updates.supported && automaticInstall.value,
    (enabled, _, cleanup) => {
      if (!enabled) return;
      let previous: boolean | undefined;
      let interactionUntil = 0;
      const report = (interaction = false) => {
        const ready = automaticReady() && idle();
        if (previous === ready && !interaction) return;
        previous = ready;
        void invoke("updates_window_activity", { idle: ready }).catch(() => {
          previous = undefined;
        });
      };
      const focus = () => {
        interactionUntil = performance.now() + 3000;
      };
      const input = () => {
        if (
          updates.phase === "ready" &&
          (!document.hasFocus() || performance.now() < interactionUntil)
        )
          report(true);
      };
      const events = [
        "pointerdown",
        "keydown",
        "beforeinput",
        "wheel",
        "drop",
        "compositionstart",
      ];
      const observer = new MutationObserver((changes) => {
        if (
          changes.some(
            (change) =>
              change.type === "attributes" ||
              [...change.addedNodes, ...change.removedNodes].some(
                (node) =>
                  node instanceof Element &&
                  (node.matches(blockers) || node.querySelector(blockers)),
              ),
          )
        )
          report();
      });
      observer.observe(document.body, {
        childList: true,
        subtree: true,
        attributeFilter: ["open", "aria-modal", "data-unsubmitted"],
      });
      const stopWatching = watch(
        () => idle() && automaticReady(),
        () => report(),
        { flush: "sync" },
      );
      window.addEventListener("focus", focus);
      for (const event of events) window.addEventListener(event, input, true);
      report();
      cleanup(() => {
        stopWatching();
        observer.disconnect();
        window.removeEventListener("focus", focus);
        for (const event of events)
          window.removeEventListener(event, input, true);
        void invoke("updates_window_activity", { idle: false }).catch(() => {});
      });
    },
    { immediate: true },
  );
}

export async function answerQuitProbe(
  token: string,
  dictating: boolean,
): Promise<void> {
  const ready = automaticReady() && !dictating;
  try {
    await invoke("updates_quit_ready", { token, ready });
  } catch {
    // Without a response the host finishes quitting without installing.
  }
}

export async function initializeUpdates(): Promise<void> {
  const current = ++generation;
  stop?.();
  stop = undefined;
  try {
    const unlisten = await listen<UpdateSnapshot>(
      "updates-changed",
      ({ payload }) => {
        if (current !== generation) return;
        ++revision;
        updateRequestError.value = null;
        applySnapshot(payload);
      },
    );
    if (current !== generation) {
      unlisten();
      return;
    }
    stop = unlisten;
    const request = revision;
    const snapshot = await invoke<UpdateSnapshot>("updates_snapshot");
    if (current === generation && request === revision) applySnapshot(snapshot);
  } catch (error) {
    if (current === generation) updateRequestError.value = error;
  }
}
export function stopUpdatesListeners(): void {
  ++generation;
  stop?.();
  stop = undefined;
}
async function request(
  command: "updates_check" | "updates_install",
  args?: { artifactId: string; abortRunning: boolean; force?: boolean },
): Promise<boolean> {
  if (!updates.supported || updateRequestPending.value) return false;
  updateRequestPending.value = true;
  updateRequestError.value = null;
  const current = generation;
  const started = revision;
  try {
    const snapshot = await invoke<UpdateSnapshot>(command, args);
    if (current === generation && started === revision && snapshot)
      applySnapshot(snapshot);
    return true;
  } catch (error) {
    if (current === generation) updateRequestError.value = error;
    return false;
  } finally {
    updateRequestPending.value = false;
  }
}
export const checkUpdates = (): Promise<boolean> => request("updates_check");
export function installUpdate(
  artifactId: string,
  abortRunning: boolean,
  force = false,
): Promise<boolean> {
  if (!updateReady() || artifactId !== updates.artifactId) {
    updateRequestError.value = "native.updates.changed";
    return Promise.resolve(false);
  }
  return request("updates_install", {
    artifactId,
    abortRunning: abortRunning || force,
    ...(force ? { force: true } : {}),
  });
}
export function updateReady(): boolean {
  return (
    updates.supported &&
    updates.artifactId != null &&
    ["ready", "install-failed"].includes(updates.phase)
  );
}
