import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  createIncidentHistory,
  type DiagnosticIncident,
} from "../diagnostics/incidents";
import DiagnosticsSettings from "./DiagnosticsSettings.vue";

vi.mock("./ModelDiagnosticsSettings.vue", () => ({
  default: { render: () => null },
}));

const { invoke, isTauri } = vi.hoisted(() => ({
  invoke: vi.fn(),
  isTauri: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke, isTauri }));
enableAutoUnmount(afterEach);
beforeEach(() => {
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
  invoke.mockReset();
  isTauri.mockReturnValue(true);
});

const occurredAt = Date.UTC(2026, 9, 14, 14, 32);
const incident: DiagnosticIncident = {
  id: "private-review-group",
  latestOccurrenceId: "private-review-occurrence",
  latestOccurrenceSeen: false,
  occurredAt,
  firstOccurredAt: occurredAt - 60_000,
  count: 3,
  source: "conversation",
  code: "io",
  appVersion: "1.2.3",
  events: [
    {
      occurredAt,
      event: "operation.finished",
      action: "save",
      outcome: "failure",
      code: "io",
    },
  ],
};

function render(requested?: DiagnosticIncident, mobile = false) {
  const history = createIncidentHistory();
  const view = mount(DiagnosticsSettings, {
    attachTo: document.body,
    props: { history, requested, mobile },
  });
  const button = (text: string) =>
    view.findAll("button").find((control) => control.text() === text)!;
  return { view, history, button };
}

test("retries unavailable history, distinguishes an empty list and labels partial history", async () => {
  invoke
    .mockRejectedValueOnce(new Error("private storage location"))
    .mockResolvedValueOnce({
      indicatorEnabled: false,
      truncated: false,
      incidents: [],
    })
    .mockResolvedValueOnce({
      indicatorEnabled: false,
      truncated: true,
      incidents: [incident],
    });
  const { view, button, history } = render();
  expect(view.get<HTMLInputElement>('[role="switch"]').element.disabled).toBe(
    true,
  );
  await flushPromises();
  expect(view.text()).toContain("Incident history is unavailable.");
  expect(view.text()).not.toContain("No unexpected incidents recorded.");
  expect(view.find("dialog").exists()).toBe(false);
  await button("Retry").trigger("click");
  await flushPromises();
  expect(view.text()).toContain("No unexpected incidents recorded.");
  expect(view.text()).not.toContain("Incident history is unavailable.");
  await history.refresh();
  await flushPromises();
  expect(view.text()).toContain("Only the most recent records are shown.");
  expect(view.get("li").text()).toContain("3 occurrences");
});

const preview = {
  token: "local-preview",
  details: { appVersion: "1.2.3", events: [], incidents: [] },
};

test("can cancel a report or send without text when history is unavailable", async () => {
  invoke
    .mockRejectedValueOnce(new Error("no history"))
    .mockResolvedValueOnce(preview)
    .mockResolvedValueOnce(preview)
    .mockResolvedValueOnce(undefined);
  const { view, button } = render(undefined, true);
  await flushPromises();
  await button("Report a bug").trigger("click");
  await flushPromises();
  expect(view.get("dialog").text()).toContain("No log entries");
  const details = view.get<HTMLTextAreaElement>("textarea[readonly]");
  expect(JSON.parse(details.element.value)).toEqual(preview.details);
  await view.get("textarea").setValue("Discard this text");
  await view.get("dialog").trigger("cancel");
  expect(invoke).toHaveBeenCalledTimes(2);
  await button("Report a bug").trigger("click");
  await flushPromises();
  expect(view.get<HTMLTextAreaElement>("textarea").element.value).toBe("");
  await button("Send report").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("diagnostic_report_send", {
    token: preview.token,
    id: expect.any(String),
    description: "",
  });
  expect(view.get("dialog").text()).toContain("Report received");
  await button("Close").trigger("click");
  await flushPromises();
  expect(button("Report a bug").element).toBe(document.activeElement);
});

test("keeps the description after an uncertain send and retries the same report only on request", async () => {
  let reject!: (error: Error) => void;
  const pending = new Promise<void>((_, fail) => {
    reject = fail;
  });
  invoke
    .mockResolvedValueOnce({ incidents: [] })
    .mockResolvedValueOnce(preview)
    .mockReturnValueOnce(pending)
    .mockResolvedValueOnce(undefined);
  const { view, button } = render();
  await flushPromises();
  await button("Report a bug").trigger("click");
  await flushPromises();
  const text = "Blank window\nGrüße";
  await view.get("textarea").setValue(text);
  await button("Send report").trigger("click");
  await view.get("dialog").trigger("cancel");
  expect(view.get("textarea").attributes("readonly")).toBeDefined();
  reject(new Error("PRIVATE_IPC_ERROR"));
  await flushPromises();
  expect(view.findAll("dialog")).toHaveLength(2);
  expect(view.text()).not.toContain("PRIVATE_IPC_ERROR");
  expect(view.text()).not.toContain("Report received");
  await button("Dismiss").trigger("click");
  expect(view.get<HTMLTextAreaElement>("textarea").element.value).toBe(text);
  expect(invoke).toHaveBeenCalledTimes(3);
  await button("Send report").trigger("click");
  await flushPromises();
  expect(invoke.mock.calls[3]).toEqual(invoke.mock.calls[2]);
  expect(view.get("dialog").text()).toContain("Report received");
});

test("opens the log folder without depending on incident history", async () => {
  invoke.mockRejectedValueOnce(new Error("history unavailable"));
  invoke.mockResolvedValueOnce(undefined);
  const { view, button } = render();
  await flushPromises();

  expect(view.text()).toContain("Incident history is unavailable.");
  await button("Open log folder").trigger("click");
  expect(invoke).toHaveBeenLastCalledWith("diagnostics_open_log_folder");
  expect(view.find("dialog").exists()).toBe(false);
});

test("shows a standard error if the log folder cannot be opened", async () => {
  invoke.mockResolvedValueOnce({
    indicatorEnabled: false,
    truncated: false,
    incidents: [],
  });
  invoke.mockRejectedValueOnce(new Error("private log location"));
  const { view, button } = render();
  await flushPromises();

  await button("Open log folder").trigger("click");
  await flushPromises();
  expect(view.get("dialog").text()).toContain(
    "The log folder couldn’t be opened.",
  );
  expect(view.text()).not.toContain("private log location");
  await button("Dismiss").trigger("click");
  expect(view.find("dialog").exists()).toBe(false);
});

test.each([
  { native: false, mobile: false },
  { native: true, mobile: true },
])(
  "hides the log folder action outside native desktop (%o)",
  async ({ native, mobile }) => {
    isTauri.mockReturnValue(native);
    invoke.mockResolvedValueOnce({
      indicatorEnabled: false,
      truncated: false,
      incidents: [],
    });
    const { button } = render(undefined, mobile);
    await flushPromises();
    expect(button("Open log folder")).toBeUndefined();
  },
);

test("reviews a grouped occurrence, focuses its detail, and returns focus to its row", async () => {
  invoke.mockImplementation(async (command: string) => {
    if (command === "diagnostic_incidents_snapshot")
      return {
        indicatorEnabled: false,
        truncated: false,
        incidents: [incident],
      };
    throw new Error("mark unavailable");
  });
  const { view, button } = render();
  await flushPromises();
  const row = view.get("li button");
  expect(row.text()).toContain("Conversation storage error");
  expect(row.text()).toContain("Chats");
  expect(row.get("time").attributes("datetime")).toBe(
    "2026-10-14T14:32:00.000Z",
  );
  await row.trigger("click");
  await flushPromises();
  expect(view.get("article h3").element).toBe(document.activeElement);
  expect(view.get("article").text()).toContain(
    "operation.finished · save · failure · io",
  );
  expect(view.get("dl").text()).toContain("First seen");
  expect(view.get("dl").text()).toContain("Last seen");
  expect(view.find("dialog").exists()).toBe(false);
  expect(invoke).toHaveBeenCalledWith("diagnostic_incidents_mark_seen", {
    occurrenceId: "private-review-occurrence",
  });
  await button("Recent incidents").trigger("click");
  expect(view.get("li button").element).toBe(document.activeElement);
});

test("includes the error type and app script position in the reviewed report", async () => {
  const requested: DiagnosticIncident = {
    ...incident,
    source: "script",
    code: "unknown",
    count: 1,
    events: [
      {
        occurredAt,
        event: "runtime.failed",
        code: "unknown",
        errorType: "type_error",
        scriptLine: 408,
        scriptColumn: 12,
      },
    ],
  };
  invoke.mockResolvedValue({
    indicatorEnabled: false,
    truncated: false,
    incidents: [requested],
  });
  const { view, button } = render(requested);
  await flushPromises();
  const evidence = "runtime.failed · unknown · type_error · app:408:12";
  expect(view.get(".incident-events").text()).toContain(evidence);
  invoke.mockResolvedValueOnce(preview);
  await button("Report a problem").trigger("click");
  await flushPromises();
  expect(view.get("pre").text()).toContain(evidence);
});

test("opens a requested incident even if it is no longer in history", async () => {
  const requested = { ...incident, count: 1, source: "task", events: [] };
  invoke.mockImplementation(async (command: string) =>
    command === "diagnostic_incidents_snapshot"
      ? { indicatorEnabled: false, truncated: false, incidents: [] }
      : undefined,
  );
  const { view, button } = render(requested);
  await flushPromises();
  const heading = view.get("article h3");
  expect(heading.text()).toBe("Unexpected background error");
  expect(heading.element).toBe(document.activeElement);
  expect(view.text()).toContain("No related events are available.");
  expect(view.emitted("reviewed")).toHaveLength(1);
  invoke.mockResolvedValueOnce(preview);
  await button("Report a problem").trigger("click");
  await flushPromises();
  expect(view.get("pre").text()).toContain("No related events are available.");
  expect(view.get("dialog").text()).not.toContain(
    "No log entries or incidents",
  );
  await button("Keep working").trigger("click");
  expect(view.find("dialog").exists()).toBe(false);
  expect(button("Report a problem").element).toBe(document.activeElement);
  await button("Recent incidents").trigger("click");
  expect(view.get("h3").element).toBe(document.activeElement);
});

test("only displays a confirmed switch value and explains a failed change", async () => {
  let confirm!: (enabled: boolean) => void;
  const change = new Promise<boolean>((resolve) => {
    confirm = resolve;
  });
  let enabled = false;
  invoke.mockImplementation(
    async (command: string, args: { enabled: boolean }) => {
      if (command === "diagnostic_incidents_snapshot")
        return { indicatorEnabled: enabled, truncated: false, incidents: [] };
      if (!args.enabled) throw new Error("private preference location");
      enabled = await change;
      return enabled;
    },
  );
  const { view, button } = render();
  await flushPromises();
  const toggle = view.get<HTMLInputElement>('[role="switch"]');
  expect(toggle.element.checked).toBe(false);
  await toggle.setValue(true);
  expect(toggle.element.checked).toBe(false);
  expect(toggle.element.disabled).toBe(true);
  expect(invoke).toHaveBeenCalledWith("diagnostic_incidents_set_indicator", {
    enabled: true,
  });
  confirm(true);
  await flushPromises();
  expect(toggle.element.checked).toBe(true);
  expect(toggle.element.disabled).toBe(false);
  await toggle.setValue(false);
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith("diagnostic_incidents_set_indicator", {
    enabled: false,
  });
  expect(toggle.element.checked).toBe(true);
  expect(view.get("dialog").text()).toContain(
    "The incident indicator setting couldn’t be changed.",
  );
  expect(view.text()).not.toContain("private preference location");
  await button("Dismiss").trigger("click");
  expect(view.find("dialog").exists()).toBe(false);
});

test("previews a bounded, frozen report without review identifiers or private event fields", async () => {
  const events = Array.from({ length: 8 }, (_, index) => ({
    occurredAt,
    event: `event${index}`,
    component: "c".repeat(96),
    action: "a".repeat(96),
    outcome: "o".repeat(96),
    code: "e".repeat(96),
    details: "private event details",
  }));
  let recorded = { ...incident, events, scope: "private workspace scope" };
  invoke.mockImplementation(async (command: string) =>
    command === "diagnostic_incidents_snapshot"
      ? { indicatorEnabled: false, truncated: false, incidents: [recorded] }
      : undefined,
  );
  const { view, history, button } = render();
  await flushPromises();
  await view.get("li button").trigger("click");
  invoke.mockResolvedValueOnce(preview);
  await button("Report a problem").trigger("click");
  await flushPromises();
  const input = view.get<HTMLTextAreaElement>("textarea");
  expect(input.element.maxLength).toBeGreaterThanOrEqual(2000);
  const description = "界".repeat(input.element.maxLength);
  await input.setValue(description);
  const evidence = view.get("pre").element.textContent!;
  expect(evidence).toContain("Code: io");
  expect(evidence).toContain("event0");
  expect(evidence).not.toContain("event7");
  expect(evidence).toContain("Additional technical details were omitted.");
  expect(evidence).not.toMatch(/private[- ]/);
  recorded = { ...recorded, code: "panic" };
  await history.refresh();
  await flushPromises();
  expect(view.get("article dl").text()).toContain("panic");
  expect(view.get("pre").element.textContent).toBe(evidence);
  expect(invoke.mock.calls.map(([command]) => command)).not.toContain(
    "diagnostic_report_send",
  );
  await button("Send report").trigger("click");
  await flushPromises();
  const body = `${description}\n\n${evidence}`;
  expect(body.length).toBe(4000);
  expect(invoke).toHaveBeenLastCalledWith("diagnostic_report_send", {
    token: preview.token,
    id: expect.any(String),
    description: body,
  });
  expect(view.get("dialog").text()).toContain("Report received");
});
