import copy from "../localization/en.diagnostics.json" with { type: "json" };

const samples = {
  index: { ...copy.index, code: "INDEX_UPDATE_ABORTED" },
  view: { ...copy.view, code: "VIEW_UNRESPONSIVE" },
};

type IncidentKind = keyof typeof samples;
type Incident = { kind: IncidentKind; times: number[] };
export const version = "0.9.4";
const seed = Date.UTC(2026, 9, 14, 14, 32);
const minute = 60_000;

export interface DiagnosticsState {
  indicator: boolean;
  pending: IncidentKind | null;
  selected: IncidentKind | null;
  history: Incident[];
  lastSimulation: "background-failed" | "retry-resolved" | null;
}

export type DiagnosticsAction =
  | { type: "indicator"; enabled: boolean }
  | { type: "background-failed" }
  | { type: "retry-resolved" }
  | { type: "review"; kind: IncidentKind }
  | { type: "history" };

export function isDiagnosticsScenario(scenario: string) {
  return (
    scenario === "settings-diagnostics" ||
    scenario === "settings-diagnostics-empty"
  );
}

export function createDiagnostics(scenario: string): DiagnosticsState {
  return {
    indicator: false,
    pending: null,
    selected: null,
    lastSimulation: null,
    history:
      scenario === "settings-diagnostics"
        ? [
            {
              kind: "index",
              times: [seed - 28 * minute, seed - 11 * minute, seed],
            },
            { kind: "view", times: [seed - 18 * 60 * minute] },
          ]
        : [],
  };
}

export function reduceDiagnostics(
  state: DiagnosticsState,
  action: DiagnosticsAction,
) {
  switch (action.type) {
    case "indicator":
      state.indicator = action.enabled;
      if (!action.enabled) state.pending = null;
      break;
    case "retry-resolved":
      state.lastSimulation = action.type;
      break;
    case "background-failed": {
      state.lastSimulation = action.type;
      const times =
        state.history.find(({ kind }) => kind === "index")?.times ?? [];
      const next = (times.at(-1) ?? seed) + minute;
      state.history = [
        { kind: "index", times: [...times, next] },
        ...state.history.filter(({ kind }) => kind !== "index"),
      ];
      if (state.indicator && state.selected !== "index")
        state.pending = "index";
      break;
    }
    case "review":
      if (!state.history.some(({ kind }) => kind === action.kind)) break;
      state.selected = action.kind;
      if (state.pending === action.kind) state.pending = null;
      break;
    case "history":
      state.selected = null;
      break;
  }
}

const dateAndTime = new Intl.DateTimeFormat("en-US", {
  timeZone: "UTC",
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});
export const shortTime = (time: number) => dateAndTime.format(time);
export const isoTime = (time: number) => new Date(time).toISOString();
const exactTime = (time: number) =>
  isoTime(time).replace("T", " ").replace(".000Z", "");

export function incidentDetails({ kind, times }: Incident) {
  const sample = samples[kind];
  const last = times.at(-1)!;
  const count = times.length;
  return {
    ...sample,
    count,
    first: times[0],
    last,
    events: [
      { time: last - 7_000, label: sample.started },
      { time: last - 1_000, label: sample.failed },
      { time: last, label: sample.stopped },
    ],
    facts: [
      { label: copy.source, value: `${sample.area} / ${sample.source}` },
      { label: copy.code, value: sample.code },
      { label: copy.version, value: version },
      ...(count > 1
        ? [{ label: copy.firstSeen, value: `${exactTime(times[0])} UTC` }]
        : []),
      {
        label: count > 1 ? copy.lastSeen : copy.occurred,
        value: `${exactTime(last)} UTC`,
      },
    ],
  };
}

export function reportEvidence(incident: ReturnType<typeof incidentDetails>) {
  return [
    incident.title,
    ...incident.facts.map(({ label, value }) => `${label}: ${value}`),
    "",
    `${incident.count > 1 ? copy.latestRelated : copy.eventHeader}:`,
    ...incident.events.map(
      ({ time, label }) => `${exactTime(time)} UTC  ${label}`,
    ),
  ].join("\n");
}
