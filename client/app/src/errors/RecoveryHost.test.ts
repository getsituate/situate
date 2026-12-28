import { mount, flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { setPreferences, initialFormats } from "@situate/localization";
import RecoveryHost from "./RecoveryHost.vue";
import {
  captureIncident,
  recoveryState,
  resetIncidents,
  resolveIncident,
} from "./runtime";
const mocks = vi.hoisted(() => ({
  request: vi.fn(),
  invoke: vi.fn(),
  repair: vi.fn(),
}));
vi.mock("./native", () => ({
  requestRecovery: mocks.request,
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("./repair", () => ({ startErrorRepair: mocks.repair }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: async () => "0.1.4" }));
let wrapper: ReturnType<typeof mount>;
beforeEach(() => {
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
  setPreferences({ language: "en", formats: initialFormats("en") });
  resetIncidents();
  mocks.request.mockReset().mockResolvedValue(undefined);
  mocks.invoke.mockReset().mockResolvedValueOnce({
    token: "local-preview",
    details: {
      appVersion: "0.1.4",
      events: [{ event: "app.started" }],
      incidents: [],
    },
  });
  mocks.repair.mockReset().mockResolvedValue({
    blocked: "errorRepair.modelRequired",
    durable: false,
    assignment: "Bounded assignment",
  });
});
afterEach(() => {
  wrapper?.unmount();
  resetIncidents();
  vi.unstubAllGlobals();
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", true);
});
const button = (name: string) =>
  wrapper.findAll("button").find((item) => item.text() === name)!;
test("sends the reviewed snapshot and filtered error only after confirmation", async () => {
  const incident = captureIncident(
    "view",
    new Error("PRIVATE_ERROR"),
    "/private/workspace",
  );
  wrapper = mount(RecoveryHost, { attachTo: document.body });
  await flushPromises();
  expect(wrapper.get("h2").text()).toBe("Oops. Something went wrong.");
  await button("Report a problem").trigger("click");
  await flushPromises();
  expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith(
    "diagnostic_report_preview",
  );
  const evidence = wrapper.get("pre").text();
  expect(evidence).toContain("Boundary: view");
  expect(evidence).toContain("Code: unknown");
  expect(evidence).toContain("App: 0.1.4");
  expect(
    wrapper.get<HTMLTextAreaElement>("textarea").element.maxLength +
      evidence.length +
      2,
  ).toBe(4000);
  expect(evidence).not.toContain(incident.id);
  expect(evidence).not.toMatch(/PRIVATE_ERROR|private\/workspace/);
  expect(
    wrapper.get<HTMLTextAreaElement>("textarea[readonly]").element.value,
  ).toContain("app.started");
  await wrapper.get("textarea").setValue("Opening notes");
  await button("Send report").trigger("click");
  await flushPromises();
  expect(mocks.invoke).toHaveBeenLastCalledWith("diagnostic_report_send", {
    token: "local-preview",
    id: expect.any(String),
    description: `Opening notes\n\n${evidence}`,
  });
  expect(wrapper.get('[role="status"]').text()).toContain("Thank you");
  await button("Close").trigger("click");
  await flushPromises();
  expect(recoveryState.page).toBeNull();
  captureIncident("view", undefined, "/private/workspace");
  await flushPromises();
  expect(recoveryState.page).toBeNull();
  expect(wrapper.find(".recovery-entry").exists()).toBe(false);
});
test("keeps the original error and submission ID when retrying an unconfirmed report", async () => {
  const incident = captureIncident("files", undefined, "scope");
  mocks.invoke.mockRejectedValueOnce(new Error("PRIVATE_ERROR"));
  wrapper = mount(RecoveryHost, { attachTo: document.body });
  await flushPromises();
  await button("Report a problem").trigger("click");
  await flushPromises();
  await wrapper.get("textarea").setValue("Opening notes");
  await button("Send report").trigger("click");
  await flushPromises();
  expect(wrapper.get('[role="alert"]').text()).toContain(
    "We couldn’t confirm receipt.",
  );
  expect(wrapper.text()).not.toContain("PRIVATE_ERROR");
  await button("Dismiss").trigger("click");
  expect(wrapper.get<HTMLTextAreaElement>("textarea").element.value).toBe(
    "Opening notes",
  );
  expect(recoveryState.active).toBe(incident);
  expect(mocks.invoke).toHaveBeenCalledTimes(2);
  await button("Send report").trigger("click");
  await flushPromises();
  expect(mocks.invoke.mock.calls[2]).toEqual(mocks.invoke.mock.calls[1]);
  expect(wrapper.text()).toContain("Report received");
});
test("a failed preview leaves recovery available without sharing the error", async () => {
  mocks.invoke.mockReset().mockRejectedValueOnce(new Error("PRIVATE_ERROR"));
  captureIncident("startup", undefined);
  wrapper = mount(RecoveryHost, { attachTo: document.body });
  await flushPromises();
  await button("Report a problem").trigger("click");
  await flushPromises();
  expect(wrapper.get('[role="alert"]').text()).toContain(
    "The report couldn’t be prepared.",
  );
  expect(wrapper.text()).not.toContain("PRIVATE_ERROR");
  await button("Dismiss").trigger("click");
  await flushPromises();
  expect(button("Reload Situate")).toBeDefined();
  expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith(
    "diagnostic_report_preview",
  );
});
test("closing an error hides only its review entry and allows new errors", async () => {
  const first = captureIncident("view", undefined, "scope");
  const pending = captureIncident("files", undefined, "other");
  wrapper = mount(RecoveryHost, { attachTo: document.body });
  await flushPromises();
  await wrapper.get('button[aria-label="Dismiss"]').trigger("click");
  await flushPromises();
  expect(recoveryState.page).toBeNull();
  expect(first.dismissed).toBe(true);
  expect(wrapper.findAll(".recovery-entry button")).toHaveLength(1);
  await button("Review error").trigger("click");
  await flushPromises();
  expect(recoveryState.active).toBe(pending);
  await wrapper.get("dialog").trigger("cancel");
  await flushPromises();
  expect(wrapper.find(".recovery-entry").exists()).toBe(false);
  const next = captureIncident("conversation", undefined, "scope");
  await flushPromises();
  expect(recoveryState.active).toBe(next);
  expect(recoveryState.page).toBe("unexpected");
});
test("failed workspace recovery remains visible and never restarts the app", async () => {
  captureIncident("view", undefined, "scope");
  mocks.request.mockRejectedValueOnce(new Error("PRIVATE_SECRET"));
  wrapper = mount(RecoveryHost, { attachTo: document.body });
  await flushPromises();
  await button("Reload workspace").trigger("click");
  await flushPromises();
  expect(mocks.request).toHaveBeenCalledExactlyOnceWith("workspace", "scope");
  expect(wrapper.get('[role="alert"]').text()).not.toContain("PRIVATE_SECRET");
  expect(recoveryState.page).toBe("unexpected");
  await button("Reload workspace").trigger("click");
  await flushPromises();
  expect(recoveryState.incidents).toHaveLength(0);
});
test("late submission does not replace another incident", async () => {
  const first = captureIncident("view", undefined, "scope");
  let complete!: () => void;
  mocks.invoke.mockReturnValueOnce(
    new Promise<void>((resolve) => {
      complete = resolve;
    }),
  );
  wrapper = mount(RecoveryHost, { attachTo: document.body });
  await flushPromises();
  await button("Report a problem").trigger("click");
  await flushPromises();
  await button("Send report").trigger("click");
  await flushPromises();
  resolveIncident(first);
  const next = captureIncident("files", undefined, "other");
  complete();
  await flushPromises();
  expect(wrapper.text()).not.toContain("Report received");
  expect(recoveryState.active?.id).toBe(next.id);
  expect(recoveryState.page).toBe("unexpected");
});
test("iOS offers reopening guidance without invoking app restart", async () => {
  captureIncident("view", undefined, "scope");
  wrapper = mount(RecoveryHost, {
    props: { mobile: true },
    attachTo: document.body,
  });
  await flushPromises();
  await button("Reopen guidance").trigger("click");
  await flushPromises();
  expect(recoveryState.page).toBe("reopen");
  expect(mocks.request).not.toHaveBeenCalled();
});
