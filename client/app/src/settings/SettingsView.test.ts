import { chooseSelect } from "../ui/select-test";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import {
  initialFormats,
  setPreferences,
  type LocalizationSnapshot,
} from "@situate/localization";
import SettingsView from "./SettingsView.vue";
import AppearanceSettings from "./AppearanceSettings.vue";
import WorkspaceContextSettings from "../onboarding/WorkspaceContextSettings.vue";
import { defaultAiSettings } from "../ai/settings";
import { getStatus } from "../ai/api";
import { invoke } from "@tauri-apps/api/core";
import { setAnalyticsPreference } from "../analytics/runtime";
vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => false,
  invoke: vi.fn(async (command: string) =>
    command === "model_failure_snapshot" ? false : defaultAiSettings(),
  ),
}));
vi.mock("../ai/api", async (original) => ({
  ...(await original<typeof import("../ai/api")>()),
  getStatus: vi.fn(async () => ({
    config: null,
    available: false,
    reason: null,
    selectedModel: null,
    modelError: null,
  })),
  listConnections: vi.fn(async () => []),
}));

const snapshot: LocalizationSnapshot = {
  language: "en",
  formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
  writable: true,
};
const props = {
  snapshot,
  loading: false,
  saving: false,
  error: "" as const,
};
beforeEach(() => {
  vi.clearAllMocks();
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  );
  setPreferences({ language: "en", formats: initialFormats("en") });
});
afterEach(() => {
  vi.unstubAllGlobals();
});

it("offers only Google and does not enable it when the test notice is dismissed", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(false);
  const wrapper = mount(SettingsView, { props });
  try {
    await wrapper.setProps({ contentId: "experimental" });
    await flushPromises();
    const toggle = wrapper.get<HTMLInputElement>('input[role="switch"]');
    expect(wrapper.findAll('input[role="switch"]')).toHaveLength(1);
    expect(wrapper.find('label[for="' + toggle.element.id + '"]').text()).toBe(
      "Google",
    );
    expect(toggle.element.checked).toBe(false);
    await toggle.setValue(true);
    const notice = wrapper.get("dialog");
    expect(notice.text()).toContain("expires after seven days");
    expect(toggle.element.checked).toBe(false);
    await notice.get("button").trigger("click");
    expect(wrapper.find("dialog").exists()).toBe(false);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("google_experiment");
  } finally {
    wrapper.unmount();
  }
});

it("routes workspace context actions and returns focus to the category on Back", async () => {
  const startChat = vi.fn();
  const wrapper = mount(SettingsView, {
    props: {
      ...props,
      workspaceScope: "garden",
      onWorkspaceContextChat: startChat,
    },
    attachTo: document.body,
    global: { stubs: { WorkspaceContextSettings: true } },
  });
  try {
    const category = wrapper
      .findAll(".settings-categories button")
      .find((button) => button.text().includes("Workspace context"))!;
    await category.trigger("click");
    expect(wrapper.emitted("navigate")).toEqual([
      [{ kind: "view", viewId: "settings", contentId: "context" }],
    ]);
    await wrapper.setProps({ contentId: "context" });
    expect(category.attributes("aria-current")).toBe("page");
    expect(wrapper.get(".settings-page-heading").text()).toBe(
      "Workspace context",
    );
    const context = wrapper.getComponent(WorkspaceContextSettings);
    expect(context.props("scope")).toBe("garden");
    expect(context.props("startChat")).toBe(startChat);
    expect(context.props("focusDocument")).toBeUndefined();
    await wrapper.setProps({ presentation: { workspaceDocument: "method" } });
    expect(context.props("focusDocument")).toBe("method");
    await wrapper.setProps({ presentation: { workspaceDocument: "other" } });
    expect(context.props("focusDocument")).toBeUndefined();
    const target = {
      kind: "view",
      viewId: "files",
      contentId: "notes.md",
    } as const;
    context.vm.$emit("navigate", target);
    expect(wrapper.emitted("navigate")?.[1]).toEqual([target]);
    await wrapper.setProps({ workspaceScope: "other" });
    const next = wrapper.getComponent(WorkspaceContextSettings);
    expect(next.props("scope")).toBe("other");
    expect(next.vm).not.toBe(context.vm);
    await wrapper.get(".settings-back").trigger("click");
    expect(wrapper.emitted("overview")).toEqual([[]]);
    await wrapper.setProps({ contentId: undefined });
    expect(document.activeElement).toBe(category.element);
    await wrapper.setProps({ contentId: "appearance" });
    expect(
      wrapper.getComponent(AppearanceSettings).props("workspaceScope"),
    ).toBe("other");
  } finally {
    wrapper.unmount();
  }
});

it.each(["ios-documents:Garden", "ios:/external"])(
  "opens Workspace context for %s",
  (workspaceScope) => {
    const wrapper = mount(SettingsView, {
      props: {
        ...props,
        mobile: true,
        workspaceScope,
        onWorkspaceContextChat: vi.fn(),
        contentId: "context",
      },
      global: { stubs: { WorkspaceContextSettings: true } },
    });
    try {
      const context = wrapper.getComponent(WorkspaceContextSettings);
      expect(context.props("scope")).toBe(workspaceScope);
      expect(!!context.props("startChat")).toBe(
        workspaceScope === "ios-documents:Garden",
      );
      expect(wrapper.get(".settings-page-heading").text()).toBe(
        "Workspace context",
      );
    } finally {
      wrapper.unmount();
    }
  },
);

it.each([
  { mobile: true, workspaceScope: "android-documents:Garden" },
  { mobile: false, workspaceScope: undefined },
])("rejects workspace context outside a supported workspace: %j", (options) => {
  const wrapper = mount(SettingsView, {
    props: { ...props, ...options, contentId: "context" },
  });
  try {
    expect(wrapper.get(".settings-categories").text()).not.toContain(
      "Workspace context",
    );
    expect(wrapper.findComponent(WorkspaceContextSettings).exists()).toBe(
      false,
    );
    expect(wrapper.get(".settings-page-heading").text()).toBe(
      "Language & formats",
    );
  } finally {
    wrapper.unmount();
  }
});

it("restores the selected category without adding a navigation entry", async () => {
  const wrapper = mount(SettingsView, {
    props: { ...props, presentation: { page: "appearance", detail: true } },
  });
  expect(wrapper.get(".settings-page-heading").text()).toBe("Appearance");
  await wrapper.get(".settings-categories button").trigger("click");
  expect(wrapper.emitted("presentation")).toBeUndefined();
  expect(wrapper.emitted("navigate")).toEqual([
    [{ kind: "view", viewId: "settings", contentId: "formats" }],
  ]);
  wrapper.unmount();
});

it("restores the former diagnostics category in Diagnostics", async () => {
  const wrapper = mount(SettingsView, {
    props: { ...props, presentation: { page: "diagnostics", detail: true } },
  });
  try {
    expect(wrapper.get(".settings-page-heading").text()).toBe("Diagnostics");
    await vi.waitFor(() =>
      expect(wrapper.get(".model-diagnostics h3").text()).toBe(
        "Troubleshooting",
      ),
    );
    expect(wrapper.emitted("presentation")).toBeUndefined();
  } finally {
    wrapper.unmount();
  }
});

it("does not load model diagnostics on the mobile AI page", async () => {
  const wrapper = mount(SettingsView, {
    props: {
      ...props,
      mobile: true,
      presentation: { page: "ai", detail: true },
    },
  });
  try {
    await vi.waitFor(() =>
      expect(wrapper.find(".ai-settings").exists()).toBe(true),
    );
    expect(wrapper.find(".model-diagnostics").exists()).toBe(false);
    expect(invoke).not.toHaveBeenCalledWith("model_failure_snapshot");
  } finally {
    wrapper.unmount();
  }
});

it("does not restore privacy before the analytics preference is available", () => {
  const wrapper = mount(SettingsView, {
    props: { ...props, presentation: { page: "analytics", detail: true } },
  });
  expect(wrapper.get(".settings-page-heading").text()).toBe(
    "Language & formats",
  );
  expect(wrapper.find(".settings-detail-open").exists()).toBe(false);
  wrapper.unmount();
});

it("keeps saving and background refresh silent while retaining initial loading and errors", async () => {
  const wrapper = mount(SettingsView, { props: { ...props, saving: true } });
  expect(wrapper.find('[role="status"]').exists()).toBe(false);
  await wrapper.setProps({ saving: false, loading: true });
  expect(wrapper.find('[role="status"]').exists()).toBe(false);
  await wrapper.setProps({ loading: false, error: "localization.saveFailed" });
  expect(wrapper.get('[role="alert"] p').text()).toBe(
    "Your settings could not be saved. Check workspace access and try again.",
  );
  await wrapper.setProps({ snapshot: null, error: "", loading: true });
  await vi.waitFor(() =>
    expect(wrapper.get('[role="status"]').text()).toBe(
      "Loading workspace settings…",
    ),
  );
  wrapper.unmount();
});

it("opens AI settings from its decorated category and manages connections inline", async () => {
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
  const wrapper = mount(SettingsView, {
    props: { ...props, workspaceScope: "garden" },
  });
  const symbols = wrapper.findAll(".settings-categories .category-symbol");
  const aiCategory = wrapper
    .findAll(".settings-categories button")
    .find((button) => button.text().includes("AI & models"))!;
  expect(aiCategory.get(".category-symbol").text()).toBe("✦");
  expect(
    wrapper
      .findAll(".settings-categories button")
      .map((button) => button.text()),
  ).toEqual(
    expect.arrayContaining([
      expect.stringContaining("Diagnostics"),
      expect.stringContaining("User guide"),
    ]),
  );
  expect(
    wrapper.get(".settings-categories button:last-child").text(),
  ).toContain("User guide");
  expect(
    symbols.every((symbol) => symbol.attributes("aria-hidden") === "true"),
  ).toBe(true);
  await aiCategory.trigger("click");
  expect(wrapper.emitted("navigate")).toEqual([
    [{ kind: "view", viewId: "settings", contentId: "ai" }],
  ]);
  await wrapper.setProps({ contentId: "ai" });
  expect(wrapper.get(".settings-page-heading").text()).toBe("AI & models");
  await vi.waitFor(() =>
    expect(wrapper.find("[id^='settings-inline-']").exists()).toBe(true),
  );
  await vi.waitFor(() =>
    expect(wrapper.find(".add-connection").exists()).toBe(true),
  );
  await flushPromises();
  await wrapper.get(".add-connection").trigger("click");
  await flushPromises();
  expect(wrapper.get(".ai-embedded h1").text()).toBe("Choose a provider");
  expect(wrapper.get(".settings-categories").isVisible()).toBe(true);
  expect(wrapper.emitted("connect")).toBeUndefined();
  wrapper.unmount();
});

it.each(["formats", "ai"] as const)(
  "retains connection drafts across categories and discards them when the workspace changes from %s",
  async (category) => {
    const wrapper = mount(SettingsView, {
      props: { ...props, workspaceScope: `draft-garden-${category}` },
    });
    expect(wrapper.find(".ai-settings").exists()).toBe(false);
    expect(getStatus).not.toHaveBeenCalled();
    const ai = () => wrapper.setProps({ contentId: "ai" });
    const formats = () => wrapper.setProps({ contentId: "formats" });
    async function addEndpoint() {
      await vi.waitFor(() =>
        expect(wrapper.find(".add-connection").exists()).toBe(true),
      );
      await flushPromises();
      await wrapper.get(".add-connection").trigger("click");
      await vi.waitFor(() =>
        expect(wrapper.find(".ai-provider-grid").exists()).toBe(true),
      );
      await wrapper
        .findAll(".ai-provider-grid button")
        .find(
          (button) =>
            button.get("strong").text() === "OpenAI-compatible server",
        )!
        .trigger("click");
    }
    await ai();
    await addEndpoint();
    await wrapper
      .get("input[id^=ai-connection-label--]")
      .setValue("Studio server");
    await wrapper
      .get("input[id^=ai-endpoint--]")
      .setValue("https://studio.example.invalid/v1");
    const reads = vi.mocked(getStatus).mock.calls.length;
    await formats();
    expect(wrapper.get(".ai-settings").isVisible()).toBe(false);
    await ai();
    expect(
      wrapper.get<HTMLInputElement>("input[id^=ai-connection-label--]").element
        .value,
    ).toBe("Studio server");
    expect(
      wrapper.get<HTMLInputElement>("input[id^=ai-endpoint--]").element.value,
    ).toBe("https://studio.example.invalid/v1");
    expect(getStatus).toHaveBeenCalledTimes(reads);
    if (category === "formats") await formats();
    await wrapper.setProps({ workspaceScope: `draft-reading-${category}` });
    await flushPromises();
    if (category === "formats") {
      expect(wrapper.find(".ai-settings").exists()).toBe(false);
      expect(getStatus).toHaveBeenCalledTimes(reads);
      await ai();
    }
    await addEndpoint();
    expect(
      wrapper.get<HTMLInputElement>("input[id^=ai-connection-label--]").element
        .value,
    ).toBe("");
    expect(
      wrapper.get<HTMLInputElement>("input[id^=ai-endpoint--]").element.value,
    ).toBe("");
    expect(wrapper.emitted("ai-settings-saved")).toBeUndefined();
    wrapper.unmount();
  },
);

it("opens workspace plugin management without replacing ordinary settings", async () => {
  const wrapper = mount(SettingsView, {
    props: { ...props, workspaceScope: "garden" },
  });
  await wrapper.get('[data-action="manage-plugins"]').trigger("click");
  expect(wrapper.emitted("plugins")).toEqual([[]]);
  expect(wrapper.find("[id^='settings-language-']").exists()).toBe(true);
  expect(wrapper.find("[id^='settings-date-']").exists()).toBe(true);
  await wrapper.setProps({ workspaceScope: undefined });
  expect(wrapper.find('[data-action="manage-plugins"]').exists()).toBe(false);
  wrapper.unmount();
});

it("changes each preference without changing the other three", async () => {
  const wrapper = mount(SettingsView, { props });
  await chooseSelect(wrapper, "[id^='settings-language-']", "de");
  expect(wrapper.emitted("change")?.[0]).toEqual([
    { language: "de", formats: snapshot.formats },
  ]);
  await chooseSelect(wrapper, "[id^='settings-time-']", "12");
  expect(wrapper.emitted("change")?.[1]).toEqual([
    { language: "en", formats: { ...snapshot.formats, time: "12" } },
  ]);
  await chooseSelect(wrapper, "[id^='settings-date-']", "ymd");
  expect(wrapper.emitted("change")?.[2]).toEqual([
    { language: "en", formats: { ...snapshot.formats, date: "ymd" } },
  ]);
  await chooseSelect(wrapper, "[id^='settings-number-']", "dot-apostrophe");
  expect(wrapper.emitted("change")?.[3]).toEqual([
    {
      language: "en",
      formats: { ...snapshot.formats, number: "dot-apostrophe" },
    },
  ]);
  wrapper.unmount();
});

it("shows format examples only in the selectors and updates its language in place", async () => {
  const wrapper = mount(SettingsView, { props });
  expect(
    wrapper.get("[id^='settings-date-'] + select option:checked").text(),
  ).toBe("31.12.2026");
  expect(
    wrapper.get("[id^='settings-time-'] + select option:checked").text(),
  ).toBe("24-hour · 14:30");
  expect(
    wrapper.get("[id^='settings-number-'] + select option:checked").text(),
  ).toBe("1.234,56");
  expect(
    wrapper
      .get('[aria-labelledby^="formats-heading-"]')
      .findAll("p, .format-preview"),
  ).toHaveLength(0);
  setPreferences({ language: "de", formats: snapshot.formats });
  await wrapper.vm.$nextTick();
  expect(wrapper.get('label[for^="settings-language-"]').text()).toBe(
    "Sprache der Oberfläche",
  );
  expect(
    wrapper.get("[id^='settings-number-'] + select option:checked").text(),
  ).toBe("1.234,56");
  wrapper.unmount();
});

it("keeps controls unavailable while saving or in a read-only workspace", async () => {
  const wrapper = mount(SettingsView, { props: { ...props, saving: true } });
  expect(
    wrapper
      .findAll("select")
      .every((select) => select.attributes("disabled") !== undefined),
  ).toBe(true);
  await wrapper.setProps({
    saving: false,
    snapshot: { ...snapshot, writable: false },
  });
  expect(
    wrapper
      .findAll("select")
      .every((select) => select.attributes("disabled") !== undefined),
  ).toBe(true);
  expect(wrapper.text()).toContain("This workspace is read-only.");
  wrapper.unmount();
});

it("offers retry without claiming settings were saved", async () => {
  const wrapper = mount(SettingsView, {
    props: { ...props, snapshot: null, error: "localization.loadFailed" },
  });
  expect(wrapper.findAll("select")).toHaveLength(0);
  await wrapper.get(".settings-error button").trigger("click");
  expect(wrapper.emitted("retry")).toHaveLength(1);
  expect(wrapper.text()).not.toContain("Settings saved.");
  wrapper.unmount();
});

it.each([false, true])(
  "confirms model failure recording in Diagnostics (mobile: %s)",
  async (mobile) => {
    const wrapper = mount(SettingsView, {
      props: { ...props, mobile },
      attachTo: document.body,
    });
    HTMLDialogElement.prototype.showModal = function () {
      this.open = true;
    };
    const dialog = () => wrapper.get("dialog");
    const click = (label: string) =>
      dialog()
        .findAll("button")
        .find((button) => button.text().trim() === label)!
        .trigger("click");
    try {
      expect(invoke).not.toHaveBeenCalledWith("model_failure_snapshot");
      expect(wrapper.get(".settings-categories").text()).not.toContain(
        "Model diagnostics",
      );
      await wrapper.setProps({ contentId: "incidents" });
      const control = () =>
        wrapper.get<HTMLInputElement>('.model-diagnostics [role="switch"]');
      await vi.waitFor(() => expect(control().element.disabled).toBe(false));
      const scope = control().attributes("aria-describedby");
      expect(wrapper.get(`#${scope}`).text()).toBe("On this device");
      expect(invoke).toHaveBeenLastCalledWith("model_failure_snapshot");
      expect(control().element.checked).toBe(false);
      expect(wrapper.find("dialog").exists()).toBe(false);
      expect(wrapper.text()).not.toContain("private information");

      await control().setValue(true);
      expect(control().element.checked).toBe(false);
      const warning = dialog().get(
        `#${dialog().attributes("aria-describedby")}`,
      );
      expect(warning.text()).toContain("separate log file on this device");
      expect(warning.text()).toContain("private information or secrets");
      await click("Cancel");
      expect(wrapper.find("dialog").exists()).toBe(false);
      expect(invoke).toHaveBeenLastCalledWith("model_failure_snapshot");

      await control().setValue(true);
      await click("Enable recording");
      await flushPromises();
      expect(invoke).toHaveBeenLastCalledWith("model_failure_set", {
        enabled: true,
      });
      expect(control().element.checked).toBe(true);

      await control().setValue(false);
      await flushPromises();
      expect(invoke).toHaveBeenLastCalledWith("model_failure_set", {
        enabled: false,
      });
      expect(wrapper.find("dialog").exists()).toBe(false);
      expect(control().element.checked).toBe(false);
    } finally {
      wrapper.unmount();
    }
  },
);

it("keeps the analytics choice when saving fails and applies a successful retry", async () => {
  const wrapper = mount(SettingsView, { props, attachTo: document.body });
  const category = () =>
    wrapper.findAll("button").find((item) => item.text().startsWith("Privacy"));
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  try {
    expect(category()).toBeUndefined();
    await setAnalyticsPreference(true);
    expect(category()).toBeDefined();
    await wrapper.setProps({ contentId: "analytics" });
    expect(wrapper.get("h2").text()).toBe("Privacy");
    expect(wrapper.get(".privacy-analytics h3").text()).toBe("Usage analytics");
    const control = wrapper.get<HTMLInputElement>('[role="switch"]');
    expect(control.element.checked).toBe(true);
    vi.mocked(invoke).mockRejectedValueOnce(new Error("unwritable"));
    await control.setValue(false);
    await flushPromises();
    expect(control.element.checked).toBe(true);
    const dialog = wrapper.get("dialog.error-dialog");
    expect(dialog.text()).toContain(
      "Could not save your analytics preference.",
    );
    await dialog.get("button").trigger("click");
    expect(wrapper.find("dialog.error-dialog").exists()).toBe(false);
    await control.setValue(false);
    await flushPromises();
    expect(invoke).toHaveBeenLastCalledWith("analytics_set_preference", {
      enabled: false,
    });
    expect(control.element.checked).toBe(false);
    await wrapper.get(".settings-back").trigger("click");
    expect(wrapper.emitted("overview")).toEqual([[]]);
  } finally {
    wrapper.unmount();
  }
});
