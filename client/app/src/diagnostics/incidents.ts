import { invoke } from "@tauri-apps/api/core";
import {
  computed,
  onBeforeUnmount,
  onMounted,
  ref,
  shallowReactive,
  watch,
} from "vue";

export interface DiagnosticEvent {
  occurredAt: number;
  event: string;
  action?: string;
  component?: string;
  outcome?: string;
  code?: string;
  errorType?: string;
  scriptLine?: number;
  scriptColumn?: number;
}

export interface DiagnosticIncident {
  id: string;
  latestOccurrenceId: string;
  latestOccurrenceSeen: boolean;
  occurredAt: number;
  firstOccurredAt: number;
  count: number;
  source: string;
  code: string;
  appVersion: string;
  events: DiagnosticEvent[];
}

interface IncidentSnapshot {
  indicatorEnabled: boolean;
  truncated: boolean;
  incidents: DiagnosticIncident[];
}

export function createIncidentHistory() {
  const state = shallowReactive({
    snapshot: null as IncidentSnapshot | null,
    unavailable: false,
    saving: false,
  });
  let known: Set<string> | undefined;
  let pending = new Set<string>();
  const seen = new Set<string>();
  let reading: Promise<void> | undefined;
  const indicator = computed(() =>
    state.snapshot?.indicatorEnabled && !state.unavailable
      ? state.snapshot.incidents.find(
          (item) =>
            pending.has(item.latestOccurrenceId) &&
            !seen.has(item.latestOccurrenceId),
        )
      : undefined,
  );

  function load(baseline = false): Promise<void> {
    if (reading) return reading;
    reading = invoke<IncidentSnapshot>("diagnostic_incidents_snapshot", {})
      .then((snapshot) => {
        const wasEnabled = state.snapshot?.indicatorEnabled;
        const next = new Set(
          snapshot.incidents.map((item) => item.latestOccurrenceId),
        );
        pending = new Set(
          !baseline && wasEnabled && snapshot.indicatorEnabled && known
            ? snapshot.incidents
                .filter(
                  ({ latestOccurrenceId: id, latestOccurrenceSeen }) =>
                    !latestOccurrenceSeen &&
                    (pending.has(id) || !known?.has(id)),
                )
                .map((item) => item.latestOccurrenceId)
            : [],
        );
        for (const id of seen) if (!next.has(id)) seen.delete(id);
        known = next;
        state.snapshot = snapshot;
        state.unavailable = false;
      })
      .catch(() => {
        state.unavailable = true;
      })
      .finally(() => {
        reading = undefined;
      });
    return reading;
  }

  async function setIndicator(enabled: boolean) {
    if (state.saving) return;
    state.saving = true;
    try {
      await reading;
      const confirmed = await invoke<boolean>(
        "diagnostic_incidents_set_indicator",
        { enabled },
      );
      pending = new Set();
      known = undefined;
      if (state.snapshot)
        state.snapshot = { ...state.snapshot, indicatorEnabled: confirmed };
      if (confirmed) await load(true);
    } finally {
      state.saving = false;
    }
  }

  async function markSeen(incident: DiagnosticIncident) {
    const id = incident.latestOccurrenceId;
    if (incident.latestOccurrenceSeen || seen.has(id)) return;
    if (known?.has(id) && state.snapshot) {
      seen.add(id);
      state.snapshot = { ...state.snapshot };
    }
    await invoke("diagnostic_incidents_mark_seen", { occurrenceId: id });
  }

  return {
    state,
    indicator,
    refresh: () => (state.saving ? (reading ?? Promise.resolve()) : load()),
    setIndicator,
    markSeen,
  };
}

export type IncidentHistory = ReturnType<typeof createIncidentHistory>;

export function useIncidentIndicator(
  history: IncidentHistory,
  ready: () => boolean,
) {
  const foreground = ref(false);
  const foregroundReady = ref(false);
  const active = computed(() => ready() && foreground.value);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let generation = 0;

  function updateForeground() {
    foreground.value =
      document.visibilityState === "visible" && document.hasFocus();
  }
  function pause() {
    foreground.value = false;
  }
  async function refresh() {
    clearTimeout(timer);
    const current = ++generation;
    if (!active.value) return;
    await history.refresh();
    if (current !== generation || !active.value) return;
    foregroundReady.value = true;
    schedule();
  }
  function schedule() {
    clearTimeout(timer);
    if (active.value && history.state.snapshot?.indicatorEnabled !== false)
      timer = setTimeout(() => void refresh(), 8_000);
  }
  watch(
    active,
    () => {
      foregroundReady.value = false;
      void refresh();
    },
    { flush: "sync" },
  );
  watch(() => history.state.snapshot?.indicatorEnabled, schedule);
  onMounted(() => {
    window.addEventListener("focus", updateForeground);
    window.addEventListener("blur", pause);
    document.addEventListener("visibilitychange", updateForeground);
    updateForeground();
  });
  onBeforeUnmount(() => {
    ++generation;
    clearTimeout(timer);
    window.removeEventListener("focus", updateForeground);
    window.removeEventListener("blur", pause);
    document.removeEventListener("visibilitychange", updateForeground);
  });
  return computed(() =>
    active.value && foregroundReady.value && !history.state.saving
      ? history.indicator.value
      : undefined,
  );
}
