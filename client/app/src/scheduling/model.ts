import { preferences, t } from "@situate/localization";
import { invoke } from "@tauri-apps/api/core";
import type { PluginScheduleRule } from "../plugins/types";

export interface Device {
  id: string;
  name: string;
}
export interface ScheduleRun {
  device: string;
  position: number;
  manual?: boolean;
  due: number;
  status: "running" | "completed" | "failed" | "skipped" | "unknown";
  conversation: string | null;
}
interface HistoryCursor {
  incarnation: string;
  positions: Record<string, number>;
  manualPositions?: Record<string, number>;
}
export interface RunPage {
  runs: ScheduleRun[];
  latestRuns?: ScheduleRun[];
  olderRuns: HistoryCursor | null;
}
export interface ScheduleRow extends RunPage {
  plugin: string;
  id: string;
  title: string;
  description: string;
  rule: PluginScheduleRule;
  paused: boolean;
  unavailable: boolean;
  allowMultipleDevices: boolean;
  historyUnavailable?: boolean;
  devices: string[];
  next: number | null;
  runningHere?: boolean;
  runVersion: string | null;
}
interface Snapshot {
  currentDevice: string;
  devices: Device[];
  schedules: ScheduleRow[];
  storageUnavailable?: boolean;
}
export type Change =
  | { operation: "pause"; plugin: string; schedule: string; paused: boolean }
  | {
      operation: "devices";
      plugin: string;
      schedule: string;
      devices: string[];
    };
export const scheduleSnapshot = (
  scope: string,
  request?: Change | { operation: "list" },
) =>
  invoke<Snapshot>("plugin_schedules", {
    scope,
    request: request ?? { operation: "list" },
  });
export const startScheduleRun = (scope: string, row: ScheduleRow) =>
  invoke<void>("plugin_schedule_run_now", {
    scope,
    plugin: row.plugin,
    schedule: row.id,
    expectedVersion: row.runVersion,
  });
export const loadScheduleHistory = (
  scope: string,
  row: ScheduleRow,
  before: HistoryCursor,
) =>
  invoke<RunPage>("plugin_schedule_history", {
    scope,
    plugin: row.plugin,
    schedule: row.id,
    before,
  });
export const runKey = (run: ScheduleRun) =>
  `${run.device}/${run.manual ? "manual" : "scheduled"}/${run.position}`;
export const scheduleEvents = "plug-in-schedules-changed";
export function statusLabel(
  status:
    ScheduleRun["status"] | "paused" | "unavailable" | "unassigned" | "ended",
) {
  switch (status) {
    case "running":
      return t("scheduling.running");
    case "completed":
      return t("scheduling.completed");
    case "failed":
      return t("scheduling.failed");
    case "skipped":
      return t("scheduling.skipped");
    case "unknown":
      return t("scheduling.unknown");
    case "paused":
      return t("scheduling.paused");
    case "unavailable":
      return t("scheduling.unavailable");
    case "unassigned":
      return t("scheduling.unassigned");
    case "ended":
      return t("scheduling.ended");
  }
}
export const scheduleKey = (schedule: ScheduleRow) =>
  `${schedule.plugin}/${schedule.id}`;

export function dateKey(instant: number) {
  const day = new Date(instant);
  return `${day.getFullYear()}-${day.getMonth() + 1}-${day.getDate()}`;
}
export function timeLabel(instant: number, timeZone?: string) {
  return new Intl.DateTimeFormat(preferences.value.language, {
    timeZone,
    hour: "2-digit",
    minute: "2-digit",
    hour12: preferences.value.formats.time === "12",
  }).format(instant);
}
export function dateLabel(instant: number, year?: "numeric") {
  return new Intl.DateTimeFormat(preferences.value.language, {
    month: "short",
    day: "numeric",
    year,
  }).format(instant);
}
export function ruleLabel(rule: PluginScheduleRule) {
  const language = preferences.value.language;
  if (rule.kind === "once") return t("scheduling.once");
  if (rule.kind === "interval") {
    const [unit, seconds] = (
      [
        ["day", 86_400],
        ["hour", 3_600],
        ["minute", 60],
        ["second", 1],
      ] as const
    ).find(([, seconds]) => rule.seconds % seconds === 0)!;
    const interval = new Intl.NumberFormat(language, {
      style: "unit",
      unit,
      unitDisplay: "long",
    }).format(rule.seconds / seconds);
    return t("scheduling.interval", { interval });
  }
  const weekday = new Intl.DateTimeFormat(language, {
    weekday: "short",
    timeZone: "UTC",
  });
  const days = [...new Set(rule.weekdays)]
    .sort((a, b) => a - b)
    .map((day) => weekday.format(Date.UTC(2000, 0, day + 2)));
  const [hours, minutes] = rule.time.split(":").map(Number);
  return t("scheduling.weekly", {
    days: new Intl.ListFormat(language).format(days),
    time: timeLabel(Date.UTC(2000, 0, 1, hours, minutes), "UTC"),
    zone: rule.timeZone ?? "",
  });
}
export function weekdayLabel(instant: number) {
  return new Intl.DateTimeFormat(preferences.value.language, {
    weekday: "long",
  }).format(instant);
}
