import copy from "../localization/en.chat-recovery.json" with { type: "json" };
import type { Call, Event } from "./model";

export const recoveryPresets = [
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

const rows = {
  access: {
    title: copy.accessTitle,
    summary: copy.accessSummary,
    evidence: copy.accessEvidence,
  },
  diagnostic: {
    title: copy.diagnosticTitle,
    summary: copy.diagnosticSummary,
    evidence: copy.diagnosticEvidence,
  },
  interrupted: {
    title: copy.interruptedTitle,
    summary: copy.interruptedSummary,
    evidence: copy.interruptedEvidence,
  },
  model: {
    title: copy.modelTitle,
    summary: copy.modelSummary,
    evidence: copy.modelEvidence,
  },
};

export function recoveryRows({ preset }: ChatRecovery) {
  const keys: (keyof typeof rows)[] = [];
  if (preset === "chat-recovery-access") keys.push("access");
  if (
    preset === "chat-recovery-diagnostic" ||
    preset === "chat-recovery-combined"
  )
    keys.push("diagnostic");
  if (preset === "chat-recovery-interrupted") keys.push("interrupted");
  if (preset === "chat-recovery-model" || preset === "chat-recovery-combined")
    keys.push("model");
  return keys.map((key) => ({ key, ...rows[key] }));
}

export function recoveryFixture(recovery: ChatRecovery): Event[] {
  const { preset, checked, answered } = recovery;
  const handled = preset === "chat-recovery-handled";
  const modelOnly = preset === "chat-recovery-model";
  const interrupted = preset === "chat-recovery-interrupted";
  const access = preset === "chat-recovery-access";
  const write = interrupted || access;
  const tool = write ? "board.post_start_time" : "board.read_start_time";
  const boardCall = (id: string, fields: Partial<Call>): Call => ({
    kind: "call",
    id,
    tool,
    label: tool,
    pluginName: "Board connector",
    visible: false,
    input: write
      ? '{"board":"Reading evening","time":"19:00"}'
      : '{"board":"Reading evening"}',
    result: interrupted
      ? ""
      : access
        ? copy.accessEvidence
        : copy.diagnosticEvidence,
    state: interrupted ? "cancelled" : "error",
    ...fields,
  });
  const events: Event[] = [
    {
      kind: "message",
      id: "recovery-request",
      speaker: "user",
      text: handled
        ? copy.handledRequest
        : write
          ? copy.publish
          : modelOnly
            ? copy.modelRequest
            : copy.lookup,
    },
  ];
  if (!modelOnly) events.push(boardCall("board-action", {}));
  if (handled)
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
  if (checked)
    events.push(
      boardCall("board-check", {
        tool: "board.read_start_time",
        label: "board.read_start_time",
        category: "read",
        input: '{"board":"Reading evening"}',
        result: "Start: 19:00",
        state: "complete",
      }),
    );
  if (handled || answered)
    events.push({
      kind: "message",
      id: "recovery-answer",
      speaker: "assistant",
      answer: true,
      text: handled
        ? copy.handledAnswer
        : modelOnly
          ? copy.modelAnswer
          : copy.combinedAnswer,
    });
  return events;
}
