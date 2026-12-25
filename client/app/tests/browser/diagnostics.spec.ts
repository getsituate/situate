import { expect, test } from "./test";
import type { Page } from "@playwright/test";
import type { DiagnosticIncident } from "../../src/diagnostics/incidents";
import { shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real", locale: "en-US" });

const time = Date.UTC(2026, 9, 14, 14, 32);
const recurring = {
  id: "PRIVATE_GROUP_ID",
  latestOccurrenceId: "PRIVATE_OCCURRENCE_ID",
  latestOccurrenceSeen: false,
  occurredAt: time,
  firstOccurredAt: time - 60_000,
  count: 3,
  source: "conversation",
  code: "io",
  appVersion: "0.1.6",
  events: [
    {
      occurredAt: time,
      event: "operation.finished",
      component: "conversation",
      action: "save",
      outcome: "failure",
      code: "io",
      details: "PRIVATE_EVENT_DETAIL",
    },
  ],
  workspaceId: "PRIVATE_WORKSPACE_ID",
  error: "PRIVATE_EXCEPTION sk-fake-key /private/files",
} satisfies DiagnosticIncident &
  Record<string, unknown> & {
    events: (DiagnosticIncident["events"][number] & { details: string })[];
  };
const standalone = {
  id: "task-group",
  latestOccurrenceId: "task-occurrence",
  latestOccurrenceSeen: false,
  occurredAt: time - 120_000,
  firstOccurredAt: time - 120_000,
  count: 1,
  source: "task",
  code: "io",
  appVersion: "0.1.6",
  events: [],
} satisfies DiagnosticIncident;

function calls(page: Page, command: string) {
  return page.evaluate(
    (name) =>
      (
        Reflect.get(window, "__ipcCalls") as {
          command: string;
          args: unknown;
        }[]
      )
        .filter((call) => call.command === name)
        .map((call) => call.args),
    command,
  );
}
async function openDiagnostics(page: Page, narrow = false) {
  if (narrow)
    await page.getByRole("button", { name: "Open navigation" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const category = page.getByRole("button", {
    name: "Diagnostics",
    exact: true,
  });
  const heading = page.getByRole("heading", {
    name: "Diagnostics",
    exact: true,
  });
  if (narrow) {
    await expect(category.or(heading)).toBeVisible();
    if (await heading.isVisible()) return;
  }
  await category.click();
}
async function refreshOnReturn(page: Page) {
  const previous = (await calls(page, "diagnostic_incidents_snapshot")).length;
  await page.evaluate(() => {
    window.dispatchEvent(new Event("blur"));
    window.dispatchEvent(new Event("focus"));
  });
  await expect
    .poll(
      async () => (await calls(page, "diagnostic_incidents_snapshot")).length,
    )
    .toBeGreaterThan(previous);
}

test(
  "lists grouped and separate incidents and hands off exactly the reviewed report",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await workspaceFixture(page, shellState, {
      diagnostics: { incidents: [recurring, standalone], truncated: true },
    });
    await page.goto("/");
    await openDiagnostics(page);
    const list = page
      .getByRole("list")
      .filter({ hasText: "Conversation storage error" });
    await expect(list.getByRole("listitem")).toHaveCount(2);
    await expect(
      page.getByText("Only the most recent records are shown."),
    ).toBeVisible();
    const row = list.getByRole("button", {
      name: /Conversation storage error/,
    });
    await expect(row).toContainText("3 occurrences");
    await visual.capture("diagnostics.recent");
    await list
      .getByRole("button", { name: /Unexpected background error/ })
      .click();
    await expect(
      page.getByText("No related events are available."),
    ).toBeVisible();
    await page.getByRole("button", { name: "Recent incidents" }).click();
    await expect(
      list.getByRole("button", { name: /Unexpected background error/ }),
    ).toBeFocused();
    await row.click();
    await expect(
      page.getByRole("heading", { name: "Conversation storage error" }),
    ).toBeFocused();
    await expect(
      page.getByText("operation.finished · conversation · save · failure · io"),
    ).toBeVisible();
    await expect(page.locator("article")).not.toContainText(
      /PRIVATE_|sk-fake-key/,
    );
    await visual.capture("diagnostics.detail");
    const open = page.getByRole("button", {
      name: "Report a problem",
      exact: true,
    });
    const report = page.getByRole("dialog", { name: "Review problem report" });
    await open.click();
    await report
      .getByLabel("What were you doing? (optional)")
      .fill("Not for submission");
    await page.keyboard.press("Escape");
    await expect(report).not.toBeVisible();
    await expect(open).toBeFocused();
    expect(await calls(page, "recovery_open_email")).toEqual([]);

    await open.click();
    const description = report.getByLabel("What were you doing? (optional)");
    await expect(description).toBeFocused();
    await description.fill("Grüße & 日本語\nWhile saving notes.");
    await expect(
      report.getByText("bugs@getsituate.com", { exact: true }),
    ).toBeVisible();
    await expect(
      report.getByText("Situate problem report", { exact: true }),
    ).toBeVisible();
    const body = [
      "Conversation storage error",
      "",
      "Grüße & 日本語",
      "While saving notes.",
      "",
      "Source: conversation",
      "Code: io",
      "App version: 0.1.6",
      "First seen: 2026-10-14T14:31:00.000Z",
      "Last seen: 2026-10-14T14:32:00.000Z",
      "3 occurrences",
      "",
      "Related events · latest occurrence:",
      "2026-10-14T14:32:00.000Z  operation.finished · conversation · save · failure · io",
    ].join("\n");
    await expect.poll(() => report.locator("pre").textContent()).toBe(body);
    await visual.capture("diagnostics.report");
    await page.evaluate(() => {
      const fixture = Reflect.get(window, "__diagnosticsFixture");
      fixture.incidents[0].code = "panic";
    });
    await refreshOnReturn(page);
    await expect.poll(() => report.locator("pre").textContent()).toBe(body);
    await report
      .getByRole("button", { name: "Open email draft", exact: true })
      .click();
    const fallback = page.getByRole("dialog", {
      name: "Email draft",
      exact: true,
    });
    await expect(fallback).toContainText("The email draft couldn’t be opened.");
    const copy = fallback.getByRole("textbox", { name: "Report text" });
    await expect(copy).toHaveValue(body);
    await visual.capture("diagnostics.mail-unavailable");
    await fallback.getByRole("button", { name: "Select report text" }).click();
    expect(
      await copy.evaluate((input: HTMLTextAreaElement) =>
        input.value.slice(input.selectionStart, input.selectionEnd),
      ),
    ).toBe(body);
    expect(await calls(page, "recovery_open_email")).toEqual([{ body }]);
    await fallback.getByRole("button", { name: "Close", exact: true }).click();
    await expect(open).toBeFocused();
    await expect(page.locator("article")).toContainText("panic");
  },
);

test(
  "sends a diagnostic report only after review even without an incident",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await workspaceFixture(page, shellState, {
      diagnostics: { incidents: [] },
    });
    await page.goto("/");
    await openDiagnostics(page);
    const open = page.getByRole("button", { name: "Report a bug" });
    await open.click();
    const dialog = page.getByRole("dialog", { name: "Report a bug" });
    const text = dialog.getByLabel("What went wrong? (optional)");
    await expect(text).toBeFocused();
    const description = "The window stayed blank after I opened a second tab.";
    await text.fill(description);
    await visual.capture("diagnostics.submit");
    await dialog.getByText("Review diagnostic data").click();
    const details = dialog.getByRole("textbox", { name: "Technical details" });
    await expect(details).toHaveValue(/app\.started/);
    await expect(details).not.toBeEditable();
    await visual.capture("diagnostics.submission-details");
    expect(await calls(page, "diagnostic_report_send")).toEqual([]);
    await dialog.getByRole("button", { name: "Send report" }).click();
    const confirmation = page.getByRole("dialog", { name: "Report received" });
    await expect(confirmation).toBeVisible();
    expect(await calls(page, "diagnostic_report_send")).toEqual([
      { token: "fixture-preview", id: expect.any(String), description },
    ]);
    await visual.capture("diagnostics.received");
    await confirmation.getByRole("button", { name: "Close" }).click();
    await expect(open).toBeFocused();
  },
);

test(
  "keeps unavailable and empty history distinct and reports a rejected toggle separately",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await workspaceFixture(page, shellState, {
      diagnostics: { incidents: [], unavailable: true, rejectSetting: true },
    });
    await page.goto("/");
    await openDiagnostics(page);
    await expect(
      page.getByText("Incident history is unavailable."),
    ).toBeVisible();
    await expect(
      page.getByText("No unexpected incidents recorded."),
    ).not.toBeVisible();
    await expect(page.getByRole("dialog")).not.toBeVisible();
    await visual.capture("diagnostics.unavailable");
    await page.evaluate(() => {
      Reflect.get(window, "__diagnosticsFixture").unavailable = false;
    });
    await page.getByRole("button", { name: "Retry", exact: true }).click();
    await expect(
      page.getByText("No unexpected incidents recorded."),
    ).toBeVisible();
    const toggle = page.getByRole("switch", {
      name: "Show new incident indicator",
    });
    await expect(toggle).not.toBeChecked();
    await visual.capture("diagnostics.empty");
    await toggle.click();
    const error = page.getByRole("dialog", {
      name: "Action could not be completed",
    });
    await expect(error).toContainText(
      "The incident indicator setting couldn’t be changed.",
    );
    await expect(error).not.toContainText("PRIVATE_IPC_ERROR");
    await error.getByRole("button", { name: "Dismiss" }).click();
    await expect(toggle).not.toBeChecked();
  },
);

test(
  "flags only new unseen occurrences and opens the detail without interrupting a draft",
  { tag: "@visual-desktop" },
  async ({ page, visual, visualEnabled }) => {
    await page.setViewportSize({ width: 600, height: 800 });
    if (!visualEnabled) await page.clock.install();
    await workspaceFixture(page, shellState, {
      diagnostics: { incidents: [recurring] },
    });
    await page.goto("/");
    await openDiagnostics(page, true);
    const flag = page.getByRole("button", { name: "View new incident" });
    const toggle = page.getByRole("switch", {
      name: "Show new incident indicator",
    });
    await expect(toggle).not.toBeChecked();
    await toggle.press("Space");
    await expect(toggle).toBeChecked();
    await expect(flag).not.toBeVisible();
    await page.reload();
    await openDiagnostics(page, true);
    await expect(toggle).toBeChecked();
    await expect(flag).not.toBeVisible();

    const back = page.getByRole("button", {
      name: "Back in this pane",
      exact: true,
    });
    await back.click();
    await expect(
      page.getByRole("heading", { name: "Settings", exact: true }),
    ).toBeVisible();
    await back.click();
    const composer = page.getByRole("textbox", {
      name: "Message",
      exact: true,
    });
    await composer.fill("Unsent work");
    await page.evaluate(() => window.dispatchEvent(new Event("error")));
    await expect(
      page.getByRole("button", { name: "Review error", exact: true }),
    ).toBeVisible();
    await expect(page.getByRole("dialog")).not.toBeVisible();
    const firstReads = (await calls(page, "diagnostic_incidents_snapshot"))
      .length;
    await page.clock.fastForward(8_100);
    await expect
      .poll(
        async () => (await calls(page, "diagnostic_incidents_snapshot")).length,
      )
      .toBeGreaterThan(firstReads);
    await expect(flag).not.toBeVisible();
    await page.evaluate(() => {
      const incident = Reflect.get(window, "__diagnosticsFixture").incidents[0];
      Object.assign(incident, {
        latestOccurrenceId: "seen-in-another-window",
        latestOccurrenceSeen: true,
        count: 4,
        occurredAt: incident.occurredAt + 1,
      });
    });
    await refreshOnReturn(page);
    await expect(flag).not.toBeVisible();
    await page.evaluate(() => {
      const incident = Reflect.get(window, "__diagnosticsFixture").incidents[0];
      Object.assign(incident, {
        latestOccurrenceId: "new-occurrence",
        latestOccurrenceSeen: false,
        count: 5,
        occurredAt: incident.occurredAt + 1,
      });
    });
    await page.clock.fastForward(8_100);
    await expect(flag).toBeVisible();
    await expect(composer).toBeFocused();
    await flag.click({ trial: true });
    await page
      .getByRole("button", { name: "Review error", exact: true })
      .click({ trial: true });
    await visual.capture("diagnostics.notice");
    await flag.press("Enter");
    await expect(
      page.getByRole("heading", { name: "Conversation storage error" }),
    ).toBeFocused();
    await expect
      .poll(() => calls(page, "diagnostic_incidents_mark_seen"))
      .toEqual([{ occurrenceId: "new-occurrence" }]);
    await expect(flag).not.toBeVisible();
    await page.getByRole("button", { name: "Recent incidents" }).click();
    await toggle.press("Space");
    await expect(toggle).not.toBeChecked();
    await expect(
      page.getByRole("button", {
        name: /Conversation storage error.*5 occurrences/,
      }),
    ).toBeVisible();
    await back.click();
    await expect(composer).toHaveValue("Unsent work");
  },
);
