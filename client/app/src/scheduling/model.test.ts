import { beforeEach, expect, it, vi } from "vitest";
import {
  dateKey,
  dateLabel,
  ruleLabel,
  timeLabel,
  weekdayLabel,
} from "./model";

const mock = vi.hoisted(() => ({
  preferences: { language: "en-US", formats: { time: "12" } },
  translate: vi.fn(),
}));
vi.mock("@situate/localization", () => ({
  preferences: { value: mock.preferences },
  t: mock.translate,
}));

beforeEach(() => {
  mock.preferences.language = "en-US";
  mock.preferences.formats.time = "12";
  mock.translate.mockReset();
});

it.each([
  [172_800, "2 days"],
  [7_200, "2 hours"],
  [180, "3 minutes"],
  [90, "90 seconds"],
] as const)(
  "formats %s seconds without rounding the interval",
  (seconds, interval) => {
    ruleLabel({ kind: "interval", start: 0, seconds });
    expect(mock.translate).toHaveBeenCalledExactlyOnceWith(
      "scheduling.interval",
      { interval },
    );
  },
);

it("deduplicates and orders scheduled weekdays in the reader’s locale using the configured wall time", () => {
  mock.preferences.language = "de-DE";
  mock.preferences.formats.time = "24";
  ruleLabel({
    kind: "weekly",
    time: "08:15",
    weekdays: [5, 1, 1],
    timeZone: "Europe/Berlin",
  });
  expect(mock.translate).toHaveBeenCalledExactlyOnceWith("scheduling.weekly", {
    days: "Mo und Fr",
    time: "08:15",
    zone: "Europe/Berlin",
  });
});

it("keeps the date, weekday, and year in local calendar terms", () => {
  const local = +new Date(2026, 10, 29, 12);
  expect(dateKey(local)).toBe("2026-11-29");
  expect(dateLabel(local)).toBe("Nov 29");
  expect(dateLabel(local, "numeric")).toBe("Nov 29, 2026");
  expect(weekdayLabel(local)).toBe("Sunday");
  expect(timeLabel(Date.UTC(2026, 10, 29, 13), "America/New_York")).toMatch(
    /08:00\sAM/,
  );
});
