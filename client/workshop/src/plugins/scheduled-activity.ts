import copy from "../localization/en.scheduled-activity.json" with { type: "json" };

export const activityCopy = copy;
export const activityToday = "2026-11-23";
export const activityTomorrow = "2026-11-24";

export const activityDevices = [
  { id: "desktop", name: "Studio Mac", current: true },
  { id: "laptop", name: "MacBook Air", current: false },
];

export interface ScheduledRun {
  status: keyof typeof copy.outcomes;
  when: string;
  device: string;
  result: string;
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
  devices: string[];
  runs: ScheduledRun[];
}

const briefHistoryDate = new Intl.DateTimeFormat("en-GB", {
  weekday: "short",
  day: "numeric",
  month: "short",
  year: "numeric",
  timeZone: "UTC",
});
const previousBriefs: ScheduledRun[] = [];
for (
  const day = new Date("2026-11-19T08:00:00Z");
  previousBriefs.length < 22;
  day.setUTCDate(day.getUTCDate() - 1)
) {
  if (day.getUTCDay() === 0 || day.getUTCDay() === 6) continue;
  previousBriefs.push({
    status: "completed",
    when: `${briefHistoryDate.format(day)} · 08:00`,
    device: "desktop",
    result: "The morning brief was saved to Daily notes.",
  });
}

const schedules: PluginSchedule[] = [
  {
    id: "morning-brief",
    plugin: "morning",
    title: "Prepare the morning brief",
    description: "Bring today’s calendar events and open tasks into one note.",
    rule: "Weekdays at 08:00",
    next: "2026-11-24T08:00",
    paused: false,
    multiple: false,
    devices: ["desktop"],
    runs: [
      {
        status: "completed",
        when: "Mon, 23 Nov at 08:00",
        device: "desktop",
        result: "The morning brief was saved to Daily notes.",
      },
      {
        status: "failed",
        when: "Fri, 20 Nov at 08:00",
        device: "desktop",
        result:
          "Calendar access expired. Sign in again to Calendar connection in Plugins.",
      },
      ...previousBriefs,
    ],
  },
  {
    id: "weekly-review",
    plugin: "weekly",
    title: "Prepare the weekly review",
    description: "Gather open projects and flag those without a next action.",
    rule: "Fridays at 16:00",
    next: "2026-11-27T16:00",
    paused: false,
    multiple: false,
    devices: ["desktop"],
    runs: [
      {
        status: "skipped",
        when: "Fri, 20 Nov at 16:00",
        device: "desktop",
        result: "The workspace was closed.",
      },
      {
        status: "completed",
        when: "Fri, 13 Nov at 16:00",
        device: "desktop",
        result: "The review was saved to Weekly notes.",
      },
    ],
  },
  {
    id: "mail-follow-up",
    plugin: "follow-up",
    title: "Follow up on unanswered mail",
    description:
      "Send a reminder for emails marked for follow-up if nobody has replied.",
    rule: "Weekdays at 10:00",
    next: "2026-11-24T10:00",
    paused: true,
    multiple: false,
    devices: ["desktop"],
    runs: [
      {
        status: "no-change",
        when: "Mon, 23 Nov at 10:00",
        device: "desktop",
        result:
          "All conversations marked for follow-up had received a reply. No email was sent.",
      },
    ],
  },
  {
    id: "local-documents",
    plugin: "computer",
    title: "Check local documents",
    description:
      "Look for new PDFs in the Documents folder on each selected device.",
    rule: "Every day at 18:00",
    next: "2026-11-23T18:00",
    paused: false,
    multiple: true,
    devices: ["desktop", "laptop"],
    runs: [
      {
        status: "no-change",
        when: "Sun, 22 Nov at 18:00",
        device: "laptop",
        result: "No new PDFs were found.",
      },
      {
        status: "completed",
        when: "Sun, 22 Nov at 18:00",
        device: "desktop",
        result: "Two new PDFs were found.",
      },
    ],
  },
];

export function createSchedules() {
  return structuredClone(schedules);
}
