import copy from "../localization/en.chat-recovery.json" with { type: "json" };
import type { Call, Event } from "./model";

export const recoveryPresets = [
  { id: "chat-recovery-unknown", label: copy.unknownPreset },
  { id: "chat-recovery-access", label: copy.accessPreset },
  { id: "chat-recovery-handled", label: copy.handledPreset },
  { id: "chat-recovery-diagnostic", label: copy.diagnosticPreset },
  { id: "chat-recovery-interrupted", label: copy.interruptedPreset },
  { id: "chat-recovery-model", label: copy.modelPreset },
  { id: "chat-recovery-combined", label: copy.combinedPreset },
] as const;

type Preset = (typeof recoveryPresets)[number]["id"];
export interface ChatRecovery {
  preset: Preset;
  checked?: boolean;
  answered?: boolean;
  investigation?: { open: boolean; draft: string; submissions: string[] };
}

type LookupEvidence = "access-denied" | "missing-start-time";
type ActionOutcome =
  | { kind: "lookup-failed"; evidence?: LookupEvidence }
  | { kind: "posting-unconfirmed"; canReadBack: boolean };
interface Turn {
  request: string;
  action?: ActionOutcome;
  answer?: string;
  responseFailed?: boolean;
}
const unknownLookup = { kind: "lookup-failed" } as const;
const diagnosticLookup = {
  kind: "lookup-failed",
  evidence: "missing-start-time",
} as const;
const turns: Record<Preset, Turn> = {
  "chat-recovery-unknown": { request: copy.lookup, action: unknownLookup },
  "chat-recovery-access": {
    request: copy.lookup,
    action: { kind: "lookup-failed", evidence: "access-denied" },
  },
  "chat-recovery-handled": {
    request: copy.handledRequest,
    action: unknownLookup,
    answer: copy.handledAnswer,
  },
  "chat-recovery-diagnostic": {
    request: copy.lookup,
    action: diagnosticLookup,
  },
  "chat-recovery-interrupted": {
    request: copy.publish,
    action: { kind: "posting-unconfirmed", canReadBack: true },
  },
  "chat-recovery-model": { request: copy.modelRequest, responseFailed: true },
  "chat-recovery-combined": {
    request: copy.lookup,
    action: diagnosticLookup,
    responseFailed: true,
  },
};

const plugin = "Board connector";
const lookup = "board.read_start_time";
const post = "board.post_start_time";
const evidenceText = {
  "access-denied": copy.accessEvidence,
  "missing-start-time": copy.diagnosticEvidence,
};

export function investigationAssignment({ preset }: ChatRecovery) {
  const { action, answer } = turns[preset];
  if (
    answer ||
    action?.kind !== "lookup-failed" ||
    action.evidence !== "missing-start-time"
  )
    return;
  return copy.assignment
    .replace("{plugin}", plugin)
    .replace("{action}", lookup)
    .replace("{evidence}", evidenceText[action.evidence]);
}

type RecoveryRow = {
  key: "action" | "response";
  label: string;
  action?: "investigate" | "check" | "answer";
  note?: string;
};
export function recoveryRows(recovery: ChatRecovery): RecoveryRow[] {
  const { action, answer, responseFailed } = turns[recovery.preset];
  const rows: RecoveryRow[] = [];
  if (!answer && action?.kind === "lookup-failed")
    rows.push({
      key: "action",
      label: copy.lookupFailed,
      note:
        action.evidence === "access-denied" ? copy.accessEvidence : undefined,
      action: investigationAssignment(recovery) ? "investigate" : undefined,
    });
  if (action?.kind === "posting-unconfirmed")
    rows.push({
      key: "action",
      label: copy.postUnconfirmed,
      note: recovery.checked ? undefined : copy.checkFirst,
      action: action.canReadBack ? "check" : undefined,
    });
  if (responseFailed)
    rows.push({
      key: "response",
      label: copy.responseFailed,
      action: "answer",
    });
  return rows;
}

export function recoveryFixture(recovery: ChatRecovery): Event[] {
  const { action, request, answer, responseFailed } = turns[recovery.preset];
  const { checked, answered } = recovery;
  const boardCall = (
    id: string,
    tool: string,
    fields: Partial<Call>,
  ): Call => ({
    kind: "call",
    id,
    tool,
    label: tool,
    pluginName: plugin,
    visible: false,
    input:
      tool === post
        ? '{"board":"Reading evening","time":"19:00"}'
        : '{"board":"Reading evening"}',
    result: "",
    ...fields,
  });
  const events: Event[] = [
    { kind: "message", id: "recovery-request", speaker: "user", text: request },
  ];
  if (action?.kind === "lookup-failed")
    events.push(
      boardCall("board-action", lookup, {
        state: "error",
        result: action.evidence ? evidenceText[action.evidence] : "",
        resultFormat: "prose",
      }),
    );
  if (action?.kind === "posting-unconfirmed") {
    events.push(boardCall("board-action", post, { state: "cancelled" }));
    if (action.canReadBack && checked)
      events.push(
        boardCall("board-check", lookup, {
          category: "read",
          result: "Start: 19:00",
          state: "complete",
        }),
      );
  }
  if (answer)
    events.push({
      kind: "call",
      id: "local-plan",
      tool: "read",
      label: "read",
      category: "read",
      args: { path: "Reading evening.md" },
      input: '{"path":"Reading evening.md"}',
      result: "Start: 19:00",
      state: "complete",
      visible: false,
    });
  if (answer || (responseFailed && answered))
    events.push({
      kind: "message",
      id: "recovery-answer",
      speaker: "assistant",
      answer: true,
      text: answer ?? (action ? copy.combinedAnswer : copy.modelAnswer),
    });
  return events;
}
