import copy from "../localization/en.scheduled-activity.json" with { type: "json" };

export const activityCopy = copy;
export const activityToday = "2026-11-23";
export const activityTomorrow = "2026-11-24";
export const activityCurrentDevice = "desktop";

export const activityDevices = [
  { id: "desktop", name: "Studio Mac", current: true },
  { id: "laptop", name: "MacBook Air", current: false },
];

export interface ScheduledRun {
  at: string;
  device: string;
  status: keyof typeof copy.outcomes;
  manual?: { id: string; finishAt?: number };
}

export interface PluginSchedule {
  id: string;
  plugin: string;
  title: string;
  description: string;
  rule: string;
  next: string;
  paused: boolean;
  multiple: boolean;
  once?: boolean;
  devices: string[];
  runs: ScheduledRun[];
}

export function formatActivityDate(at: string, year?: "numeric") {
  return new Intl.DateTimeFormat("en-US", {
    month: "short",
    day: "numeric",
    year,
    timeZone: "UTC",
  }).format(new Date(at));
}

export function formatActivityTime(at: string) {
  return new Intl.DateTimeFormat("en-US", {
    hour: "2-digit",
    minute: "2-digit",
    timeZone: "UTC",
  }).format(new Date(at));
}

export function isRunningHere(schedule: PluginSchedule) {
  return schedule.runs.some(
    (run) => run.device === activityCurrentDevice && run.status === "running",
  );
}

export function exceptionLabel(status: keyof typeof copy.exceptions) {
  return copy.reasons[status];
}

const previousBriefs: ScheduledRun[] = [];
for (
  const day = new Date("2026-11-19T08:00:00Z");
  previousBriefs.length < 22;
  day.setUTCDate(day.getUTCDate() - 1)
) {
  if (day.getUTCDay() === 0 || day.getUTCDay() === 6) continue;
  previousBriefs.push({
    at: day.toISOString(),
    device: "desktop",
    status: "completed",
  });
}

const schedules: PluginSchedule[] = [
  {
    id: "morning-brief",
    plugin: "morning",
    title: "Prepare the morning brief",
    description: "Bring today’s calendar events and open tasks into one note.",
    rule: "Mon, Tue, Wed, Thu, and Fri at 08:00 AM · Europe/Berlin",
    next: "2026-11-24T08:00:00Z",
    paused: false,
    multiple: false,
    devices: ["desktop"],
    runs: [
      { at: "2026-11-23T08:00:00Z", device: "desktop", status: "completed" },
      { at: "2026-11-20T08:00:00Z", device: "desktop", status: "failed" },
      ...previousBriefs,
    ],
  },
  {
    id: "weekly-review",
    plugin: "weekly",
    title: "Prepare the weekly review",
    description: "Gather open projects and flag those without a next action.",
    rule: "Fri at 04:00 PM · Europe/Berlin",
    next: "2026-11-27T16:00:00Z",
    paused: false,
    multiple: false,
    devices: ["desktop"],
    runs: [
      { at: "2026-11-20T16:00:00Z", device: "desktop", status: "skipped" },
      { at: "2026-11-13T16:00:00Z", device: "desktop", status: "completed" },
    ],
  },
  {
    id: "mail-follow-up",
    plugin: "follow-up",
    title: "Follow up on unanswered mail",
    description:
      "Send a reminder for emails marked for follow-up if nobody has replied.",
    rule: "Mon, Tue, Wed, Thu, and Fri at 10:00 AM · Europe/Berlin",
    next: "2026-11-24T10:00:00Z",
    paused: true,
    multiple: false,
    devices: ["desktop"],
    runs: [
      { at: "2026-11-23T10:00:00Z", device: "desktop", status: "completed" },
    ],
  },
  {
    id: "local-documents",
    plugin: "computer",
    title: "Check local documents",
    description:
      "Look for new PDFs in the Documents folder on each selected device.",
    rule: "Every 1 day",
    next: "2026-11-23T18:00:00Z",
    paused: false,
    multiple: true,
    devices: ["desktop", "laptop"],
    runs: [
      { at: "2026-11-22T18:00:00Z", device: "laptop", status: "completed" },
      { at: "2026-11-22T18:00:00Z", device: "desktop", status: "completed" },
    ],
  },
];

export function createSchedules() {
  return structuredClone(schedules);
}
