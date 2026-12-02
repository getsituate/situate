import { afterEach, expect, test } from "vitest";
import { initialFormats, setPreferences } from "@situate/localization";
import { fitsRecoveryDraft, prepareProblemReport } from "./report";

afterEach(() => {
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", true);
  setPreferences({ language: "en", formats: initialFormats("en") });
});

test("checks both native limits and uses the native unreserved percent-encoding set", () => {
  expect(fitsRecoveryDraft("x".repeat(8192))).toBe(true);
  expect(fitsRecoveryDraft("x".repeat(8193))).toBe(false);
  expect(fitsRecoveryDraft("!".repeat(8169))).toBe(true);
  expect(fitsRecoveryDraft("!".repeat(8170))).toBe(false);
  expect(fitsRecoveryDraft("界".repeat(2730))).toBe(false);
  expect(fitsRecoveryDraft("Grüße\r\n日本語\t& ? # + %")).toBe(true);
  expect(fitsRecoveryDraft("control\u0085")).toBe(false);
});

test.each(["en", "de"] as const)(
  "bounds frozen evidence before optional multibyte descriptions (%s)",
  (language) => {
    Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
    setPreferences({ language, formats: initialFormats(language) });
    const evidence = [
      "Code: io",
      "First event: " + "界".repeat(600),
      "Event too long: " + "界".repeat(600),
    ];
    const format = prepareProblemReport(evidence, "Unexpected error");
    evidence[0] = "Changed after review";
    const omitted =
      language === "de"
        ? "Weitere technische Details wurden weggelassen."
        : "Additional technical details were omitted.";
    const details = `Code: io\nFirst event: ${"界".repeat(600)}\n${omitted}`;
    expect(format("")).toBe(`Unexpected error\n\n${details}`);
    const maximum = format("界".repeat(2001));
    expect(maximum).toBe(
      `Unexpected error\n\n${"界".repeat(2000)}\n\n${details}`,
    );
    expect(fitsRecoveryDraft(maximum)).toBe(true);
    expect(format(" Word\r\nDetails\0 here ")).toBe(
      `Unexpected error\n\nWord\nDetails here\n\n${details}`,
    );
  },
);
