import { afterEach, expect, test } from "vitest";
import { initialFormats, setPreferences } from "@situate/localization";
import {
  availableDescriptionLength,
  incidentReportEvidence,
  reportDescription,
} from "./report";

afterEach(() => {
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", true);
  setPreferences({ language: "en", formats: initialFormats("en") });
});

test("keeps complete evidence when it fits alongside 2000 UTF-16 units", () => {
  const line = "界".repeat(1998);
  const evidence = incidentReportEvidence([line]);
  expect(evidence).toBe(line);
  expect(availableDescriptionLength(evidence)).toBe(2000);
  expect(reportDescription("", evidence)).toBe(line);
  expect(reportDescription("📝".repeat(1000), evidence)).toHaveLength(4000);
});

test.each(["en", "de"] as const)(
  "omits whole events and shows the omission in the submitted text (%s)",
  (language) => {
    Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
    setPreferences({ language, formats: initialFormats(language) });
    const event = "event0 " + "界".repeat(1000);
    const evidence = incidentReportEvidence([
      "Code: io",
      event,
      "event1 " + "界".repeat(1000),
    ]);
    const omitted =
      language === "de"
        ? "Weitere technische Details wurden weggelassen."
        : "Additional technical details were omitted.";
    expect(reportDescription("Saving", evidence)).toBe(
      `Saving\n\nCode: io\n${event}\n${omitted}`,
    );
    expect(availableDescriptionLength(evidence)).toBeGreaterThanOrEqual(2000);
  },
);
