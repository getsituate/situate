import { paneVisibility } from "../layout/pane-visibility";
import { chooseSelect } from "../ui/select-test";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { ref } from "vue";
import { mount, flushPromises, enableAutoUnmount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import {
  getStatus,
  loadModelCatalog,
  listConnections,
  refreshModels,
  selectConnection,
  type Status,
} from "../ai/api";
import * as modelCatalog from "../ai/model-catalog";
import { refreshWorkspaceChats, workspaceChatActivity } from "../ai/chat";
import AiConnections from "../ai/AiConnections.vue";
import { defaultAiSettings, workspaceAiSettings } from "../ai/settings";
import AiSettings from "./AiSettings.vue";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const listen = vi.hoisted(() => vi.fn());
vi.mock("../window-events", () => ({ listenInWindow: listen }));
const refreshChat = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("../ai/chat", () => ({
  refreshWorkspaceChats: refreshChat,
  workspaceChatActivity: vi.fn(() => ({
    running: false,
    selectingModel: false,
  })),
}));
vi.mock("../ai/api", async (original) => ({
  ...(await original<typeof import("../ai/api")>()),
  getStatus: vi.fn(),
  refreshModels: vi.fn(),
  selectConnection: vi.fn(),
  loadModelCatalog: vi.fn(),
  listConnections: vi.fn().mockResolvedValue([]),
}));
enableAutoUnmount(afterEach);
beforeEach(() => {
  listen.mockReset().mockResolvedValue(vi.fn());
  vi.mocked(listConnections).mockReset().mockResolvedValue([]);
  vi.mocked(refreshModels).mockReset();
  vi.mocked(workspaceChatActivity)
    .mockReset()
    .mockReturnValue({ running: false, selectingModel: false });
  refreshChat.mockReset().mockResolvedValue();
  vi.mocked(refreshWorkspaceChats).mockClear();
  vi.mocked(loadModelCatalog).mockReset().mockResolvedValue(modelCatalog);
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  vi.mocked(invoke).mockReset().mockResolvedValue(defaultAiSettings());
  vi.mocked(getStatus)
    .mockReset()
    .mockResolvedValue({
      config: { provider: "openai", endpoint: null },
      available: true,
      reason: null,
      selectedModel: null,
      modelError: null,
    });
});
test("without an open workspace settings stay disabled and do not read storage", async () => {
  const wrapper = mount(AiSettings);
  await flushPromises();
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeDefined();
  expect(invoke).not.toHaveBeenCalled();
  expect(getStatus).not.toHaveBeenCalled();
  expect(listConnections).not.toHaveBeenCalled();
});
test("without a selected connection, model settings are disabled without a read or retry error", async () => {
  vi.mocked(getStatus).mockResolvedValue({
    config: null,
    available: false,
    reason: null,
    selectedModel: null,
    modelError: null,
  });
  vi.mocked(invoke).mockRejectedValue("native.ai.access.required");
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "no-selected-connection" },
  });
  await flushPromises();
  expect(invoke).not.toHaveBeenCalledWith(
    "ai_settings_load",
    expect.anything(),
  );
  expect(loadModelCatalog).not.toHaveBeenCalled();
  expect(wrapper.find(".settings-error").exists()).toBe(false);
  const thinking = wrapper.get("[id^='settings-thinking-']");
  expect(thinking.attributes("disabled")).toBeDefined();
  expect(thinking.attributes("aria-describedby")).toBeUndefined();
  expect(wrapper.find(".thinking-explanation").exists()).toBe(false);
});
test("inline selection defaults hidden while comments stay enabled", async () => {
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "ui-defaults" },
  });
  await flushPromises();
  expect(
    wrapper.get<HTMLInputElement>("[id^='settings-inline-']").element.checked,
  ).toBe(false);
  expect(
    wrapper.get<HTMLInputElement>("[id^='settings-generated-']").element
      .checked,
  ).toBe(true);
});
test.each([
  "showInlineModel",
  "showContextUsage",
  "generatedComments",
] as const)(
  "%s switch keeps the saved value when persistence fails",
  async (setting) => {
    const wrapper = mount(AiSettings, {
      props: { workspaceScope: `switch-failure-${setting}` },
    });
    await flushPromises();
    const selector =
      setting === "showInlineModel"
        ? "[id^='settings-inline-']"
        : setting === "showContextUsage"
          ? "[id^='settings-context-']"
          : "[id^='settings-generated-']";
    const control = wrapper.get<HTMLInputElement>(selector);
    expect(control.attributes("role")).toBe("switch");
    const saved = control.element.checked;
    vi.mocked(invoke).mockRejectedValueOnce("native.ai.storage.busy");
    await control.setValue(!saved);
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith(
      "ai_settings_save",
      expect.objectContaining({
        settings: expect.objectContaining({ [setting]: !saved }),
      }),
    );
    expect(control.element.checked).toBe(saved);
    expect(wrapper.find(".settings-error[role=alert]").exists()).toBe(true);
    expect(wrapper.emitted("saved")).toBeUndefined();
  },
);

test("custom chat and comment model hints localize their selected identities", async () => {
  vi.mocked(getStatus).mockResolvedValue({
    config: { provider: "custom", endpoint: "https://example.com/v1" },
    catalog: { source: "manual", models: [] },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: null,
  });
  vi.mocked(invoke).mockResolvedValue({
    ...defaultAiSettings(),
    chat: { model: "chat-model", thinking: "off", catalogRevision: null },
    comment: { model: "comment-model", thinking: "off", catalogRevision: null },
  });
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "ui-custom-models" },
  });
  await flushPromises();
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("placeholder"),
  ).toBe('⟦model.selectedLabel:{"name":"chat-model"}⟧');
  expect(
    wrapper.get("[id^='settings-comment-model-']").attributes("placeholder"),
  ).toBe('⟦model.selectedLabel:{"name":"comment-model"}⟧');
  vi.mocked(invoke).mockResolvedValue(defaultAiSettings());
  await wrapper.setProps({ workspaceScope: "ui-custom-empty" });
  await flushPromises();
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("placeholder"),
  ).toBe("⟦ai.modelID⟧");
  expect(
    wrapper.get("[id^='settings-comment-model-']").attributes("placeholder"),
  ).toBe("⟦ai.modelID⟧");
});
test("an unresolved recommendation remains the saved preference instead of an empty selection", async () => {
  vi.mocked(getStatus).mockResolvedValue({
    config: {
      provider: "openai",
      endpoint: null,
      connectionId: "empty-catalog",
    },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: "native.ai.model.required",
    catalog: { source: "account", models: [] },
  });
  vi.mocked(invoke).mockResolvedValue({
    ...defaultAiSettings(),
    chat: {
      model: "recommended",
      thinking: "recommended",
      catalogRevision: null,
    },
    comment: {
      model: "recommended",
      thinking: "recommended",
      catalogRevision: null,
    },
  });
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "unresolved-default" },
  });
  await flushPromises();
  for (const id of ["settings-chat-model", "settings-comment-model"]) {
    expect(
      wrapper.get<HTMLButtonElement>(`[id^=${id}-]`).attributes("data-value"),
    ).toBe("recommended");
    expect(
      wrapper
        .get(`[id^=${id}-] + select option[value="recommended"]`)
        .attributes("disabled"),
    ).toBeDefined();
  }
  expect(
    vi
      .mocked(invoke)
      .mock.calls.some(([command]) => command === "ai_settings_save"),
  ).toBe(false);
});

test("a custom connection does not present Recommended as a server model ID", async () => {
  vi.mocked(getStatus).mockResolvedValue({
    config: { provider: "custom", endpoint: "http://localhost:8888/v1" },
    catalog: { source: "manual", models: [] },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: "native.ai.model.required",
  });
  vi.mocked(invoke).mockResolvedValue({
    ...defaultAiSettings(),
    chat: {
      model: "recommended",
      thinking: "recommended",
      catalogRevision: null,
    },
    comment: {
      model: "recommended",
      thinking: "recommended",
      catalogRevision: null,
    },
  });
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "custom-recommended" },
  });
  await flushPromises();
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("placeholder"),
  ).toBe("⟦ai.modelID⟧");
  expect(
    wrapper.get("[id^='settings-comment-model-']").attributes("placeholder"),
  ).toBe("⟦ai.modelID⟧");
});

test.each(["provider", "unknown", "manual"] as const)(
  "a custom connection uses its reported models and permits manual IDs only without discovery (%s)",
  async (source) => {
    vi.mocked(getStatus).mockResolvedValue({
      config: { provider: "custom", endpoint: "https://example.com/v1" },
      available: true,
      reason: null,
      selectedModel: null,
      modelError: null,
      catalog: { source, models: source === "provider" ? ["server/chat"] : [] },
    });
    vi.mocked(invoke).mockResolvedValue(defaultAiSettings());
    const wrapper = mount(AiSettings, {
      props: { workspaceScope: "custom-models" },
    });
    await flushPromises();
    expect(wrapper.find("input[id^=settings-chat-model-]").exists()).toBe(
      source === "manual",
    );
    expect(
      wrapper
        .find('[id^=settings-chat-model-] + select option[value="server/chat"]')
        .exists(),
    ).toBe(source === "provider");
    expect(
      wrapper
        .find('[id^=settings-chat-model-] + select option[value="recommended"]')
        .exists(),
    ).toBe(false);
  },
);

test("stale account choices allow unrelated toggles and one-model-at-a-time repair", async () => {
  const saved = {
    ...defaultAiSettings(),
    chat: {
      model: "openai/gpt-5.4",
      thinking: "off" as const,
      catalogRevision: null,
    },
    comment: {
      model: "openai/gpt-4o-mini",
      thinking: "off" as const,
      catalogRevision: null,
    },
  };
  vi.mocked(getStatus).mockResolvedValue({
    config: { provider: "openrouter", endpoint: null },
    available: true,
    reason: null,
    selectedModel: saved.chat.model,
    modelError: "native.ai.model.savedUnavailable",
    catalog: { source: "account", models: ["openai/gpt-6.1-sol"] },
  });
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === "ai_settings_save"
      ? (args as { settings: unknown }).settings
      : saved,
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "stale-choice-repair" },
  });
  await flushPromises();
  await wrapper.get("[id^='settings-inline-']").setValue(true);
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("ai_settings_save", {
    scope: "stale-choice-repair",
    chatEdit: "preserve",
    settings: { ...saved, showInlineModel: true },
  });
  await chooseSelect(
    wrapper,
    "[id^='settings-chat-model-']",
    "openai/gpt-6.1-sol",
  );
  await flushPromises();
  expect(
    workspaceAiSettings("stale-choice-repair").state.settings,
  ).toMatchObject({
    showInlineModel: true,
    chat: { model: "openai/gpt-6.1-sol" },
    comment: saved.comment,
  });
  await chooseSelect(
    wrapper,
    "[id^='settings-comment-model-']",
    "openai/gpt-6.1-sol",
  );
  await flushPromises();
  expect(
    workspaceAiSettings("stale-choice-repair").state.settings,
  ).toMatchObject({
    showInlineModel: true,
    chat: { model: "openai/gpt-6.1-sol" },
    comment: { model: "openai/gpt-6.1-sol" },
  });
});
test("comment selection persists separately with lowest verified effort", async () => {
  const saved = {
    ...defaultAiSettings(),
    chat: {
      model: "gpt-6.1-sol",
      thinking: "high" as const,
      catalogRevision: null,
    },
  };
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === "ai_settings_save"
      ? (args as { settings: unknown }).settings
      : saved,
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "ui-comments" },
  });
  await flushPromises();
  await vi.waitFor(() =>
    expect(
      wrapper
        .findAll("[id^='settings-comment-model-'] + select option")
        .some((option) => option.attributes("value") === "gpt-6.1-sol"),
    ).toBe(true),
  );
  await chooseSelect(wrapper, "[id^='settings-comment-model-']", "gpt-6.1-sol");
  await flushPromises();
  expect(workspaceAiSettings("ui-comments").state.settings).toMatchObject({
    chat: { model: "gpt-6.1-sol", thinking: "high" },
    comment: { model: "gpt-6.1-sol", thinking: "low" },
  });
});
test("recommendation options wait for the loaded catalog and selection uses only its models", async () => {
  let finish!: (value: typeof modelCatalog) => void;
  vi.mocked(loadModelCatalog).mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const saved = {
    ...defaultAiSettings(),
    chat: {
      model: "gpt-6.1-sol",
      thinking: "high" as const,
      catalogRevision: null,
    },
  };
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === "ai_settings_save"
      ? (args as { settings: unknown }).settings
      : saved,
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "ui-ranked-static" },
  });
  await flushPromises();
  expect(
    wrapper.findAll(
      '[id^=settings-chat-model-] + select option[value="recommended"], [id^=settings-comment-model-] + select option[value="recommended"]',
    ),
  ).toHaveLength(0);
  const mini = modelCatalog
    .availableChatModels({ provider: "openai", endpoint: null })
    .filter((model) => model.id === "gpt-4o-mini");
  expect(mini).toHaveLength(1);
  finish({ ...modelCatalog, availableChatModels: () => mini });
  await flushPromises();
  expect(
    wrapper.findAll(
      '[id^=settings-chat-model-] + select option[value="recommended"], [id^=settings-comment-model-] + select option[value="recommended"]',
    ),
  ).toHaveLength(2);
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("data-value"),
  ).toBe("gpt-6.1-sol");
  await chooseSelect(wrapper, "[id^='settings-comment-model-']", "recommended");
  await flushPromises();
  expect(workspaceAiSettings("ui-ranked-static").state.settings).toMatchObject({
    chat: { model: "gpt-6.1-sol", thinking: "high" },
    comment: { model: "recommended", thinking: "recommended" },
  });
  await chooseSelect(wrapper, "[id^='settings-chat-model-']", "recommended");
  await flushPromises();
  expect(
    workspaceAiSettings("ui-ranked-static").state.settings?.chat,
  ).toMatchObject({ model: "recommended", thinking: "recommended" });
});
test.each(["failed", "empty"])(
  "a %s model catalog offers no recommendation",
  async (state) => {
    if (state === "failed")
      vi.mocked(loadModelCatalog).mockRejectedValue(
        new Error("Catalog unavailable"),
      );
    else
      vi.mocked(loadModelCatalog).mockResolvedValue({
        ...modelCatalog,
        availableChatModels: () => [],
      });
    const wrapper = mount(AiSettings, {
      props: { workspaceScope: `ui-ranked-${state}` },
    });
    await flushPromises();
    expect(
      wrapper.findAll(
        '[id^=settings-chat-model-] + select option[value="recommended"], [id^=settings-comment-model-] + select option[value="recommended"]',
      ),
    ).toHaveLength(0);
    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter(([command]) => command === "ai_settings_save"),
    ).toHaveLength(0);
  },
);
test("a failed post-save status check disables edits even when the list reloads", async () => {
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "unverified-save" },
  });
  await flushPromises();
  vi.mocked(getStatus).mockRejectedValueOnce("native.ai.storage.invalid");
  vi.mocked(listConnections).mockResolvedValueOnce([
    {
      config: { provider: "openai", endpoint: null, connectionId: "work" },
      available: false,
      reason: "native.ai.access.rejected",
      selectedModel: null,
      modelError: null,
    },
  ]);
  await wrapper.get("[id^='settings-inline-']").setValue(true);
  await flushPromises();
  expect(wrapper.emitted("saved")).toHaveLength(1);
  expect(wrapper.get(".connections li").text()).toContain(
    "⟦native.ai.access.rejected⟧",
  );
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeDefined();
});

test("a late status read after saving cannot override a newer renewal failure", async () => {
  const scope = "post-save-renewal";
  const initial: Status = {
    config: {
      provider: "openai",
      endpoint: null,
      connectionId: "work",
      auth: "oauth",
    },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  vi.mocked(getStatus).mockResolvedValue(initial);
  vi.mocked(listConnections).mockResolvedValue([initial]);
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  let finish!: () => void;
  vi.mocked(getStatus).mockReturnValueOnce(
    new Promise((resolve) => {
      finish = () => resolve(initial);
    }),
  );
  await wrapper.get("[id^='settings-inline-']").setValue(true);
  await flushPromises();
  const blocked = {
    ...initial,
    available: false,
    reason: "native.ai.access.rejected",
  };
  vi.mocked(getStatus).mockResolvedValue(blocked);
  vi.mocked(listConnections).mockResolvedValue([blocked]);
  const changed = listen.mock.calls.find(
    ([name]) => name === "ai-models-changed",
  )![1];
  changed({ payload: scope });
  await flushPromises();
  expect(wrapper.get(".connections li").text()).toContain(
    "⟦native.ai.access.rejected⟧",
  );
  finish();
  await flushPromises();
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeDefined();
});

test("a catalog change during save reloads thinking for the new recommended model", async () => {
  const scope = "recommendation-change";
  const updated = {
    ...defaultAiSettings(),
    chat: {
      model: "recommended",
      thinking: "high" as const,
      catalogRevision: null,
    },
    showInlineModel: true,
  };
  const initial = {
    ...updated,
    showInlineModel: false,
    chat: { ...updated.chat, thinking: "low" as const },
  };
  let current: typeof updated | typeof initial = initial;
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === "ai_settings_save") {
      current = updated;
      listen.mock.calls[0][1]({ payload: scope });
      return (args as { settings: unknown }).settings;
    }
    return current;
  });
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  await wrapper.get("[id^='settings-inline-']").setValue(true);
  await flushPromises();
  expect(invoke).toHaveBeenCalledWith(
    "ai_settings_save",
    expect.objectContaining({ chatEdit: "preserve" }),
  );
  expect(workspaceAiSettings(scope).state.settings).toEqual(updated);
});

test("a model saved from a closed pane updates the resolved recommendation in the remaining pane", async () => {
  const scope = "shared-preferences";
  const initial: Status = {
    config: { provider: "openai", endpoint: null },
    available: true,
    reason: null,
    selectedModel: "gpt-4o-mini",
    modelError: null,
    catalog: { source: "account", models: ["gpt-6.1-sol", "gpt-4o-mini"] },
  };
  vi.mocked(getStatus).mockResolvedValue(initial);
  let current = {
    ...defaultAiSettings(),
    chat: {
      model: "gpt-4o-mini",
      thinking: "recommended" as const,
      catalogRevision: null,
    },
  };
  let finish!: () => void;
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === "ai_settings_save")
      return new Promise((resolve) => {
        finish = () => {
          current = (args as { settings: typeof current }).settings;
          vi.mocked(getStatus).mockResolvedValue({
            ...initial,
            selectedModel: "gpt-6.1-sol",
          });
          modelsChanged(scope);
          resolve(current);
        };
      });
    return current;
  });
  const firstPane = mount(AiSettings, { props: { workspaceScope: scope } });
  const other = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  const thinking = "[id^='settings-thinking-'] + select option[value='high']";
  expect(other.find(thinking).exists()).toBe(false);
  await chooseSelect(firstPane, "[id^='settings-chat-model-']", "recommended");
  firstPane.unmount();
  finish();
  await flushPromises();
  expect(
    other.get("[id^='settings-chat-model-']").attributes("data-value"),
  ).toBe("recommended");
  expect(other.find(thinking).exists()).toBe(true);
  expect(getStatus).toHaveBeenCalledTimes(3);
  expect(refreshChat).not.toHaveBeenCalled();
});

test("a renewal notification during save preserves the confirmed edit and updates access", async () => {
  const scope = "saving-renewal";
  let finish!: () => void;
  let saved = defaultAiSettings();
  vi.mocked(invoke).mockImplementation(async (command) =>
    command === "ai_settings_save"
      ? new Promise((resolve) => {
          finish = () => {
            saved = { ...saved, showInlineModel: true };
            resolve(saved);
          };
        })
      : saved,
  );
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  await wrapper.get("[id^='settings-inline-']").setValue(true);
  vi.mocked(getStatus).mockResolvedValue({
    config: { provider: "openai", endpoint: null },
    available: false,
    reason: "native.ai.access.rejected",
    selectedModel: null,
    modelError: null,
  });
  const changed = listen.mock.calls.find(
    ([name]) => name === "ai-models-changed",
  )![1];
  changed({ payload: scope });
  await flushPromises();
  finish();
  await flushPromises();
  expect(wrapper.emitted("saved")).toEqual([[saved]]);
  expect(getStatus).toHaveBeenCalledTimes(2);
  expect(listConnections).toHaveBeenCalledTimes(2);
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeDefined();
});
test("an unmounted workspace settings view cannot emit completion from a pending save", async () => {
  let finish!: (value: unknown) => void;
  vi.mocked(invoke).mockImplementation(async (command) =>
    command === "ai_settings_save"
      ? new Promise((resolve) => {
          finish = resolve;
        })
      : defaultAiSettings(),
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "ui-unmounted-save" },
  });
  await flushPromises();
  await wrapper.get("[id^='settings-inline-']").setValue(true);
  wrapper.unmount();
  finish({ ...defaultAiSettings(), showInlineModel: true });
  await flushPromises();
  expect(wrapper.emitted("saved")).toBeUndefined();
});
test.each(["unmount", "switch"])(
  "connection refresh cannot emit stale settings after %s during chat refresh",
  async (action) => {
    let finish!: () => void;
    listen.mockRejectedValueOnce(new Error("listener unavailable"));
    refreshChat.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    const wrapper = mount(AiSettings, {
      props: { workspaceScope: `ui-chat-refresh-${action}` },
    });
    await vi.waitFor(() =>
      expect(wrapper.findComponent(AiConnections).exists()).toBe(true),
    );
    await flushPromises();
    wrapper.getComponent(AiConnections).vm.$emit("changed");
    await flushPromises();
    expect(refreshWorkspaceChats).toHaveBeenCalledWith(
      `ui-chat-refresh-${action}`,
    );
    if (action === "unmount") wrapper.unmount();
    else await wrapper.setProps({ workspaceScope: "ui-chat-refresh-new" });
    finish();
    await flushPromises();
    expect(wrapper.emitted("saved")).toBeUndefined();
  },
);
test.each(["account", "provider"] as const)(
  "%s catalog filters recommendations without overwriting a saved model",
  async (source) => {
    const state: Status = {
      config: { provider: "openai", endpoint: null, connectionId: "work" },
      available: true,
      selectedModel: "gpt-6.1-sol",
      modelError: null,
      reason: null,
      catalog: { source, models: ["gpt-4o-mini"] },
    };
    vi.mocked(getStatus).mockResolvedValue(state);
    const saved = {
      ...defaultAiSettings(),
      chat: {
        model: "gpt-6.1-sol",
        thinking: "high" as const,
        catalogRevision: null,
      },
    };
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === "ai_settings_save"
        ? (args as { settings: unknown }).settings
        : saved,
    );
    const wrapper = mount(AiSettings, {
      props: { workspaceScope: `discovery-${source}` },
    });
    await flushPromises();
    expect(
      wrapper
        .get<HTMLButtonElement>("[id^='settings-chat-model-']")
        .attributes("data-value"),
    ).toBe("gpt-6.1-sol");
    expect(
      wrapper.get("[id^='settings-chat-model-']").attributes("disabled"),
    ).toBeUndefined();
    expect(
      wrapper.findAll(
        '[id^=settings-chat-model-] + select option[value="gpt-5.4"]',
      ),
    ).toHaveLength(0);
    expect(wrapper.get(".model-discovery").text()).toBe(
      "⟦settings.ai.modelList⟧⟦ai.models.refresh⟧",
    );
    await chooseSelect(
      wrapper,
      "[id^='settings-comment-model-']",
      "recommended",
    );
    await flushPromises();
    expect(
      workspaceAiSettings(`discovery-${source}`, "work").state.settings,
    ).toMatchObject({
      chat: { model: "gpt-6.1-sol", thinking: "high" },
      comment: { model: "recommended", thinking: "recommended" },
    });
  },
);
function twoConnections() {
  const first: Status = {
    config: {
      provider: "openai",
      endpoint: null,
      connectionId: "personal",
      auth: "oauth",
    },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  const second = {
    ...first,
    config: { ...first.config!, connectionId: "work" },
  };
  vi.mocked(getStatus).mockResolvedValue(first);
  vi.mocked(listConnections).mockResolvedValue([first, second]);
  return { first, second };
}
function modelsChanged(scope: string) {
  for (const [name, callback] of listen.mock.calls)
    if (name === "ai-models-changed") callback({ payload: scope });
}

test.each([true, false])(
  "connection selection updates the other pane once (source closed: %s)",
  async (closed) => {
    const { second } = twoConnections();
    const open = (workspaceScope: string) =>
      mount(AiSettings, { props: { workspaceScope } });
    const firstPane = open("shared-selection");
    const secondPane = open("shared-selection");
    const other = open("other-selection");
    await flushPromises();
    let finish!: (selected: Status) => void;
    vi.mocked(selectConnection).mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    await firstPane.get(".connections select").setValue("work");
    if (closed) firstPane.unmount();
    vi.mocked(getStatus).mockResolvedValue(second);
    modelsChanged("shared-selection");
    finish(second);
    await flushPromises();
    expect(getStatus).toHaveBeenCalledTimes(closed ? 4 : 5);
    expect(refreshChat).not.toHaveBeenCalled();
    expect(secondPane.getComponent(AiConnections).props("selected")).toBe(
      "work",
    );
    expect(other.getComponent(AiConnections).props("selected")).toBe(
      "personal",
    );
  },
);

test("without an event listener a connection change still reloads one shared snapshot", async () => {
  const { second } = twoConnections();
  const scope = "select-connection";
  listen.mockRejectedValueOnce(new Error("listener unavailable"));
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  const select = wrapper.get<HTMLSelectElement>(".connections select");
  expect(select.element.value).toBe("personal");
  expect(getStatus).toHaveBeenCalledTimes(1);
  expect(listConnections).toHaveBeenCalledTimes(1);
  vi.mocked(selectConnection).mockResolvedValueOnce(second);
  vi.mocked(getStatus).mockResolvedValue(second);
  await select.setValue("work");
  await flushPromises();
  expect(selectConnection).toHaveBeenCalledWith(scope, "work");
  expect(select.element.value).toBe("work");
  for (const command of ["ai_settings_load", "ai_check_model_catalog"]) {
    const calls = vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === command);
    expect(calls.map(([, args]) => args)).toEqual([
      { scope, connectionId: "personal" },
      { scope, connectionId: "work" },
    ]);
  }
  expect(getStatus).toHaveBeenCalledTimes(2);
  expect(listConnections).toHaveBeenCalledTimes(2);
});
test("a delayed connection list cannot replace the next workspace's selection", async () => {
  const { first, second } = twoConnections();
  let finish!: (items: Status[]) => void;
  vi.mocked(listConnections).mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "before-switch" },
  });
  await flushPromises();
  expect(wrapper.get(".add-connection").attributes("disabled")).toBeDefined();
  vi.mocked(getStatus).mockResolvedValue(second);
  vi.mocked(listConnections).mockResolvedValue([second]);
  await wrapper.setProps({ workspaceScope: "after-switch" });
  await flushPromises();
  const select = wrapper.get<HTMLSelectElement>(".connections select");
  expect(select.element.value).toBe("work");
  finish([first]);
  await flushPromises();
  expect(select.element.value).toBe("work");
  expect(select.element.disabled).toBe(false);
  expect(wrapper.get(".connections li").text()).toContain(
    "⟦ai.connections.selected⟧",
  );
});
test("manual discovery uses the native notification to update other views once", async () => {
  const { first } = twoConnections();
  const scope = "manual-refresh";
  const pane = mount(AiSettings, { props: { workspaceScope: scope } });
  mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  vi.mocked(refreshModels).mockImplementationOnce(async () => {
    modelsChanged(scope);
    return first;
  });
  await pane.get(".model-discovery button").trigger("click");
  await flushPromises();
  expect(getStatus).toHaveBeenCalledTimes(4);
  expect(listConnections).toHaveBeenCalledTimes(4);
  expect(refreshChat).not.toHaveBeenCalled();
});

test("an uncertain connection change refreshes the list without hiding the action error", async () => {
  const scope = "uncertain-connection";
  const { first, second } = twoConnections();
  const pane = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  vi.mocked(selectConnection).mockImplementationOnce(async () => {
    vi.mocked(getStatus).mockResolvedValue(second);
    vi.mocked(listConnections).mockResolvedValue([first, second]);
    modelsChanged(scope);
    throw "native.ai.access.durability";
  });
  await pane.get(".connections select").setValue("work");
  await flushPromises();
  expect(pane.getComponent(AiConnections).props("selected")).toBe("work");
  expect(pane.text()).toContain("⟦native.ai.access.durability⟧");
});

test("partial reload failures never leave a stale connection marked as ready", async () => {
  const scope = "partial";
  const { first, second } = twoConnections();
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  const changed = listen.mock.calls.find(
    ([name]) => name === "ai-models-changed",
  )![1];
  const work = () => wrapper.findAll(".connections li")[1].text();
  expect(work()).toContain("⟦ai.connections.ready⟧");
  vi.mocked(listConnections).mockRejectedValueOnce("native.ai.storage.busy");
  changed({ payload: scope });
  await flushPromises();
  expect(work()).not.toContain("⟦ai.connections.ready⟧");
  expect(work()).toContain("⟦ai.connections.unverified⟧");

  vi.mocked(listConnections).mockResolvedValueOnce([
    first,
    { ...second, available: false, reason: "native.ai.access.rejected" },
  ]);
  vi.mocked(getStatus).mockRejectedValueOnce("native.ai.storage.busy");
  changed({ payload: scope });
  await flushPromises();
  expect(work()).toContain("⟦native.ai.access.rejected⟧");
  expect(wrapper.text()).not.toContain("⟦ai.connections.selected⟧");
  expect(wrapper.get(".connections [role=alert]").text()).toContain(
    "⟦native.ai.storage.busy⟧",
  );
  await wrapper.get(".connection-retry").trigger("click");
  await flushPromises();
  expect(work()).toContain("⟦ai.connections.ready⟧");
  expect(wrapper.find("[role=alert]").exists()).toBe(false);
  expect(getStatus).toHaveBeenCalledTimes(4);
  expect(listConnections).toHaveBeenCalledTimes(4);
});

test("visible settings recheck access after missed renewal notifications", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  try {
    const { first, second } = twoConnections();
    listen.mockRejectedValueOnce(new Error("listener unavailable"));
    const wrapper = mount(AiSettings, {
      props: { workspaceScope: "missed-visible" },
    });
    await flushPromises();
    const row = () => wrapper.get(".connections li").text();
    expect(row()).toContain("⟦ai.connections.ready⟧");
    const rejected = {
      ...first,
      available: false,
      reason: "native.ai.access.rejected",
    };
    vi.mocked(getStatus).mockResolvedValue(rejected);
    vi.mocked(listConnections).mockResolvedValue([rejected, second]);
    await vi.advanceTimersByTimeAsync(30_000);
    await flushPromises();
    expect(row()).toContain("⟦native.ai.access.rejected⟧");
    expect(row()).not.toContain("⟦ai.connections.ready⟧");
    await wrapper.setProps({ visible: false });
    await vi.advanceTimersByTimeAsync(60_000);
    expect(listConnections).toHaveBeenCalledTimes(2);
    wrapper.unmount();
  } finally {
    vi.useRealTimers();
  }
});

test("returning to settings reloads both views when the renewal listener failed", async () => {
  const { first, second } = twoConnections();
  listen.mockRejectedValueOnce(new Error("listener unavailable"));
  const pane = ref(true);
  const wrapper = mount(AiSettings, {
    global: { provide: { [paneVisibility]: pane } },
    props: { workspaceScope: "missed-renewal" },
  });
  await flushPromises();
  const row = () => wrapper.get(".connections li").text();
  expect(row()).toContain("⟦ai.connections.ready⟧");
  pane.value = false;
  await flushPromises();
  const rejected = {
    ...first,
    available: false,
    reason: "native.ai.access.rejected",
  };
  vi.mocked(getStatus).mockResolvedValue(rejected);
  vi.mocked(listConnections).mockResolvedValue([rejected, second]);
  pane.value = true;
  await flushPromises();
  expect(row()).toContain("⟦native.ai.access.rejected⟧");
  expect(row()).not.toContain("⟦ai.connections.ready⟧");
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("disabled"),
  ).toBeDefined();
  expect(getStatus).toHaveBeenCalledTimes(2);
  expect(listConnections).toHaveBeenCalledTimes(2);
});

test("a retryable renewal warns on the affected connection and allows another attempt", async () => {
  const { first, second } = twoConnections();
  const scope = "transient-renewal";
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  const warning = { ...first, reason: "native.ai.request.refreshFailed" };
  vi.mocked(getStatus).mockResolvedValueOnce(warning);
  vi.mocked(listConnections).mockResolvedValueOnce([warning, second]);
  modelsChanged(scope);
  await flushPromises();
  const rows = () =>
    wrapper.findAll(".connections li").map((row) => row.text());
  expect(rows()[0]).toContain("⟦native.ai.request.refreshFailed⟧");
  expect(rows()[0]).not.toContain("⟦ai.connections.ready⟧");
  expect(rows()[1]).toContain("⟦ai.connections.ready⟧");
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("disabled"),
  ).toBeUndefined();
  vi.mocked(refreshModels).mockResolvedValueOnce(first);
  await wrapper.get(".model-discovery button").trigger("click");
  await flushPromises();
  expect(refreshModels).toHaveBeenCalledWith(scope, "personal");
  expect(rows()[0]).toContain("⟦ai.connections.ready⟧");
  expect(rows()[1]).toContain("⟦ai.connections.ready⟧");
});

test("an open connection list reflects failed renewal and recovery only in its workspace", async () => {
  const { first: personal, second: work } = twoConnections();
  const wrapper = mount(AiSettings, { props: { workspaceScope: "garden" } });
  await flushPromises();
  const changed = listen.mock.calls.find(
    ([name]) => name === "ai-models-changed",
  )![1];
  const rows = () =>
    wrapper.findAll(".connections li").map((row) => row.text());
  const ready = "⟦ai.connections.ready⟧";
  expect(rows()[1]).toContain(ready);
  vi.mocked(listConnections).mockResolvedValue([
    personal,
    { ...work, available: false, reason: "native.ai.access.rejected" },
  ]);
  changed({ payload: "elsewhere" });
  await flushPromises();
  expect(getStatus).toHaveBeenCalledTimes(1);
  expect(listConnections).toHaveBeenCalledTimes(1);
  expect(rows()[1]).toContain(ready);
  changed({ payload: "garden" });
  await flushPromises();
  expect(rows()[0]).toContain(ready);
  expect(rows()[1]).not.toContain(ready);
  expect(rows()[1]).toContain("⟦native.ai.access.rejected⟧");
  vi.mocked(listConnections).mockResolvedValue([personal, work]);
  changed({ payload: "garden" });
  await flushPromises();
  expect(rows()[1]).toContain(ready);
});

test("explicit refresh failure keeps the saved model but offers no unobserved models", async () => {
  const initial: Status = {
    config: { provider: "openai", endpoint: null, connectionId: "work" },
    available: true,
    selectedModel: "gpt-6.1-sol",
    modelError: null,
    reason: null,
    catalog: { source: "account", models: ["gpt-6.1-sol"] },
  };
  vi.mocked(getStatus).mockResolvedValue(initial);
  const saved = {
    ...defaultAiSettings(),
    chat: {
      model: "gpt-6.1-sol",
      thinking: "high" as const,
      catalogRevision: null,
    },
  };
  vi.mocked(invoke).mockResolvedValue(saved);
  const recovered: Status = {
    ...initial,
    catalog: { source: "provider", models: ["gpt-4o-mini"] },
  };
  vi.mocked(refreshModels)
    .mockRejectedValueOnce("ai.models.lookupFailed")
    .mockResolvedValueOnce(recovered);
  vi.mocked(getStatus)
    .mockResolvedValueOnce(initial)
    .mockResolvedValueOnce(initial)
    .mockResolvedValueOnce(recovered);
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "discovery-refresh" },
  });
  await flushPromises();
  await wrapper.get(".model-discovery button").trigger("click");
  await flushPromises();
  expect(refreshModels).toHaveBeenCalledWith("discovery-refresh", "work");
  expect(wrapper.get("dialog[open] [role=alert]").text()).toBe(
    "⟦ai.models.lookupFailed⟧",
  );
  expect(
    wrapper
      .find('[id^=settings-chat-model-] + select option[value="gpt-6.1-sol"]')
      .exists(),
  ).toBe(true);
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("disabled"),
  ).toBeUndefined();
  expect(
    wrapper
      .find('[id^=settings-chat-model-] + select option[value="gpt-5.4"]')
      .exists(),
  ).toBe(false);
  await wrapper.get(".model-discovery button").trigger("click");
  await flushPromises();
  expect(wrapper.find(".model-discovery [role=alert]").exists()).toBe(false);
  expect(
    wrapper
      .find('[id^=settings-chat-model-] + select option[value="gpt-5.4"]')
      .exists(),
  ).toBe(false);
  expect(
    wrapper
      .get<HTMLButtonElement>("[id^='settings-chat-model-']")
      .attributes("data-value"),
  ).toBe("gpt-6.1-sol");
  expect(refreshChat).not.toHaveBeenCalled();
  expect(
    vi
      .mocked(invoke)
      .mock.calls.some(([command]) => command === "ai_settings_save"),
  ).toBe(false);
});
test.each(["native.ai.storage.busy", "native.ai.catalog.connectionChanged"])(
  "empty discovery has no recommendation and %s retains the previous selection",
  async (reason) => {
    vi.mocked(getStatus).mockResolvedValue({
      config: { provider: "openai", endpoint: null },
      available: true,
      selectedModel: "gpt-5.4",
      reason: null,
      modelError: null,
      catalog: { source: "provider", models: [] },
    });
    vi.mocked(refreshModels).mockRejectedValue(reason);
    vi.mocked(invoke).mockResolvedValue({
      ...defaultAiSettings(),
      chat: { model: "gpt-5.4", thinking: "off", catalogRevision: null },
      comment: { model: "gpt-4o-mini", thinking: "off", catalogRevision: null },
    });
    const wrapper = mount(AiSettings, {
      props: { workspaceScope: "discovery-empty" },
    });
    await flushPromises();
    expect(
      wrapper.findAll(
        '[id^=settings-chat-model-] + select option[value="recommended"], [id^=settings-comment-model-] + select option[value="recommended"]',
      ),
    ).toHaveLength(0);
    expect(wrapper.text()).toContain("⟦ai.models.empty⟧");
    await wrapper.get(".model-discovery button").trigger("click");
    await flushPromises();
    expect(wrapper.get("dialog[open] [role=alert]").text()).toBe(`⟦${reason}⟧`);
    expect(
      wrapper
        .get<HTMLButtonElement>("[id^='settings-chat-model-']")
        .attributes("data-value"),
    ).toBe("gpt-5.4");
    expect(
      wrapper
        .get<HTMLButtonElement>("[id^='settings-comment-model-']")
        .attributes("data-value"),
    ).toBe("gpt-4o-mini");
    expect(refreshChat).not.toHaveBeenCalled();
  },
);
test("a renewal notification retries an initially unreadable connection", async () => {
  const scope = "unreadable-at-open";
  vi.mocked(getStatus).mockResolvedValue({
    config: null,
    available: false,
    reason: "native.ai.storage.busy",
    selectedModel: null,
    modelError: null,
  });
  vi.mocked(listConnections).mockResolvedValue([
    {
      config: { provider: "openai", endpoint: null, connectionId: "work" },
      available: true,
      reason: null,
      selectedModel: null,
      modelError: null,
    },
  ]);
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  expect(wrapper.get(".settings-error button").text()).toContain(
    "⟦localization.retry⟧",
  );
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeDefined();
  const ready: Status = {
    config: {
      provider: "openai",
      endpoint: null,
      connectionId: "work",
      auth: "oauth",
    },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  vi.mocked(getStatus).mockResolvedValue(ready);
  vi.mocked(listConnections).mockResolvedValue([ready]);
  listen.mock.calls.find(([name]) => name === "ai-models-changed")![1]({
    payload: scope,
  });
  await flushPromises();
  expect(wrapper.get(".connections li").text()).toContain(
    "⟦ai.connections.ready⟧",
  );
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeUndefined();
});

test("a renewal completed during listener registration is reflected in both settings views", async () => {
  let subscribed!: () => void;
  listen.mockReturnValueOnce(
    new Promise((resolve) => {
      subscribed = () => resolve(vi.fn());
    }),
  );
  const pending: Status = {
    config: {
      provider: "openai",
      endpoint: null,
      connectionId: "work",
      auth: "oauth",
    },
    available: false,
    reason: "native.ai.request.refreshing",
    selectedModel: null,
    modelError: null,
  };
  vi.mocked(getStatus).mockResolvedValue(pending);
  vi.mocked(listConnections).mockResolvedValue([pending]);
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "during-subscribe" },
  });
  await flushPromises();
  const renewed = { ...pending, available: true, reason: null };
  vi.mocked(getStatus).mockResolvedValue(renewed);
  vi.mocked(listConnections).mockResolvedValue([renewed]);
  subscribed();
  await flushPromises();
  expect(wrapper.get(".connections li").text()).toContain(
    "⟦ai.connections.ready⟧",
  );
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeUndefined();
});

test("settings reconcile a renewal notification received while preferences load", async () => {
  const scope = "loading-renewal";
  const initial: Status = {
    config: {
      provider: "openai",
      endpoint: null,
      connectionId: "work",
      auth: "oauth",
    },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: null,
    catalog: { source: "account", models: ["gpt-4o-mini"] },
  };
  vi.mocked(getStatus).mockResolvedValue(initial);
  vi.mocked(listConnections).mockResolvedValue([initial]);
  let finish!: () => void;
  vi.mocked(invoke).mockReturnValueOnce(
    new Promise((resolve) => {
      finish = () => resolve(defaultAiSettings());
    }),
  );
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  expect(workspaceAiSettings(scope, "work").state.loading).toBe(true);
  const changed = listen.mock.calls.find(
    ([name]) => name === "ai-models-changed",
  )![1];
  const blocked = {
    ...initial,
    available: false,
    reason: "native.ai.access.rejected",
  };
  vi.mocked(getStatus).mockResolvedValue(blocked);
  vi.mocked(listConnections).mockResolvedValue([blocked]);
  changed({ payload: scope });
  await flushPromises();
  finish();
  await flushPromises();
  expect(wrapper.get(".connections li").text()).toContain(
    "⟦native.ai.access.rejected⟧",
  );
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("disabled"),
  ).toBeDefined();
  vi.mocked(getStatus).mockResolvedValue(initial);
  vi.mocked(listConnections).mockResolvedValue([initial]);
  changed({ payload: scope });
  await flushPromises();
  expect(
    wrapper.get("[id^='settings-chat-model-']").attributes("disabled"),
  ).toBeUndefined();
});

test.each([true, false])(
  "manual refresh updates both settings views after failed renewal (listener: %s)",
  async (listening) => {
    const scope = "unconfirmed-renewal-" + listening;
    if (!listening)
      listen.mockRejectedValueOnce(new Error("listener unavailable"));
    const initial: Status = {
      config: {
        provider: "openai",
        endpoint: null,
        connectionId: "work",
        auth: "oauth",
      },
      available: true,
      reason: null,
      selectedModel: null,
      modelError: null,
      catalog: { source: "account", models: ["gpt-4o-mini"] },
    };
    vi.mocked(getStatus).mockResolvedValue(initial);
    vi.mocked(listConnections).mockResolvedValue([initial]);
    const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
    await flushPromises();
    const control = () => wrapper.get("[id^='settings-chat-model-']");
    expect(control().attributes("disabled")).toBeUndefined();
    const changed = listen.mock.calls.find(
      ([name]) => name === "ai-models-changed",
    )![1];
    const reason = "native.ai.request.refreshUnconfirmed";
    const blocked = { ...initial, available: false, reason };
    vi.mocked(refreshModels).mockImplementationOnce(async () => {
      vi.mocked(getStatus).mockResolvedValue(blocked);
      vi.mocked(listConnections).mockResolvedValue([blocked]);
      if (listening) changed({ payload: scope });
      throw reason;
    });
    await wrapper.get(".model-discovery button").trigger("click");
    await flushPromises();
    expect(getStatus).toHaveBeenCalledTimes(2);
    expect(listConnections).toHaveBeenCalledTimes(2);
    expect(wrapper.get(".connections li").text()).toContain(`⟦${reason}⟧`);
    expect(wrapper.get("dialog[open] [role=alert]").text()).toBe(`⟦${reason}⟧`);
    expect(control().attributes("disabled")).toBeDefined();
  },
);

test("a retained settings page checks the catalog when it becomes visible", async () => {
  vi.mocked(getStatus).mockResolvedValue({
    config: { provider: "openai", endpoint: null, connectionId: "work" },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: null,
  });
  const visible = ref(true);
  const wrapper = mount(AiSettings, {
    global: { provide: { [paneVisibility]: visible } },
    props: { workspaceScope: "hidden-catalog", visible: false },
  });
  await flushPromises();
  const checks = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === "ai_check_model_catalog");
  expect(checks()).toHaveLength(0);
  await wrapper.setProps({ visible: true });
  expect(checks()).toHaveLength(1);
  await wrapper.setProps({ visible: false });
  await wrapper.setProps({ visible: true });
  expect(checks()).toHaveLength(2);
  visible.value = false;
  await flushPromises();
  await wrapper.setProps({ visible: false });
  await wrapper.setProps({ visible: true });
  expect(checks()).toHaveLength(2);
  visible.value = true;
  await flushPromises();
  expect(checks()).toHaveLength(3);
});

test("model refresh keeps a selection changed without an event during discovery", async () => {
  const initial: Status = {
    config: { provider: "openai", endpoint: null, connectionId: "work" },
    available: true,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  const selected: Status = {
    ...initial,
    config: { ...initial.config!, connectionId: "personal" },
    available: false,
    reason: "native.ai.access.rejected",
  };
  vi.mocked(getStatus)
    .mockResolvedValueOnce(initial)
    .mockResolvedValue(selected);
  vi.mocked(listConnections).mockResolvedValue([initial, selected]);
  vi.mocked(refreshModels).mockResolvedValue(initial);
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "discovery-selection" },
  });
  await flushPromises();
  await wrapper.get(".model-discovery button").trigger("click");
  await flushPromises();
  expect(wrapper.getComponent(AiConnections).props("selected")).toBe(
    "personal",
  );
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeDefined();
});

test("manual discovery and a concurrent renewal share one read of the latest access state", async () => {
  const { first } = twoConnections();
  const scope = "discovery-renewal";
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  const changed = listen.mock.calls.find(
    ([name]) => name === "ai-models-changed",
  )![1];
  vi.mocked(refreshModels).mockImplementationOnce(async () => {
    const blocked = {
      ...first,
      available: false,
      reason: "native.ai.access.rejected",
    };
    vi.mocked(getStatus).mockResolvedValue(blocked);
    vi.mocked(listConnections).mockResolvedValue([blocked]);
    changed({ payload: scope });
    return first;
  });
  await wrapper.get(".model-discovery button").trigger("click");
  await flushPromises();
  expect(wrapper.get(".connections li").text()).toContain(
    "⟦native.ai.access.rejected⟧",
  );
  expect(
    wrapper.get("[id^='settings-inline-']").attributes("disabled"),
  ).toBeDefined();
  expect(getStatus).toHaveBeenCalledTimes(2);
  expect(listConnections).toHaveBeenCalledTimes(2);
});
test("a late model refresh cannot replace another workspace's catalog", async () => {
  const initial: Status = {
    config: { provider: "openai", endpoint: null, connectionId: "one" },
    available: true,
    selectedModel: null,
    modelError: null,
    reason: null,
    catalog: { source: "unknown", models: [] },
  };
  vi.mocked(getStatus).mockResolvedValue(initial);
  let finish!: (value: Status) => void;
  vi.mocked(refreshModels).mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "discovery-before-switch" },
  });
  await flushPromises();
  await wrapper.get(".model-discovery button").trigger("click");
  vi.mocked(getStatus).mockResolvedValue({
    ...initial,
    config: { ...initial.config!, connectionId: "two" },
    catalog: { source: "account", models: ["gpt-6.1-sol"] },
  });
  await wrapper.setProps({ workspaceScope: "discovery-after-switch" });
  await flushPromises();
  finish({
    ...initial,
    catalog: { source: "account", models: ["gpt-4o-mini"] },
  });
  await flushPromises();
  expect(
    wrapper
      .find('[id^=settings-chat-model-] + select option[value="gpt-4o-mini"]')
      .exists(),
  ).toBe(false);
  expect(
    wrapper
      .find('[id^=settings-chat-model-] + select option[value="gpt-6.1-sol"]')
      .exists(),
  ).toBe(true);
  expect(
    wrapper.get(".model-discovery button").attributes("disabled"),
  ).toBeUndefined();
  expect(refreshChat).not.toHaveBeenCalled();
});
test("model refresh can update the catalog while a response is running", async () => {
  vi.mocked(workspaceChatActivity).mockReturnValue({
    running: true,
    selectingModel: false,
  });
  const initial: Status = {
    config: { provider: "openai", endpoint: null, connectionId: "work" },
    available: true,
    selectedModel: null,
    modelError: null,
    reason: null,
    catalog: { source: "account", models: ["gpt-4o-mini"] },
  };
  const latest: Status = {
    ...initial,
    catalog: { source: "account", models: ["gpt-6.1-sol"] },
  };
  vi.mocked(getStatus).mockResolvedValueOnce(initial).mockResolvedValue(latest);
  vi.mocked(refreshModels).mockResolvedValue(latest);
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "discovery-running" },
  });
  await flushPromises();
  const button = wrapper.get<HTMLButtonElement>(".model-discovery button");
  expect(button.element.disabled).toBe(false);
  await button.trigger("click");
  await flushPromises();
  expect(refreshModels).toHaveBeenCalledWith("discovery-running", "work");
  expect(getStatus).toHaveBeenCalledTimes(2);
  expect(listConnections).toHaveBeenCalledTimes(2);
  expect(
    wrapper
      .find('[id^=settings-chat-model-] + select option[value="gpt-6.1-sol"]')
      .exists(),
  ).toBe(true);
});
test("a stale save in the previous workspace never emits a saved event into the next", async () => {
  let finish!: (value: unknown) => void;
  vi.mocked(invoke).mockImplementation(async (command) =>
    command === "ai_settings_save"
      ? new Promise((resolve) => {
          finish = resolve;
        })
      : defaultAiSettings(),
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "ui-stale-a" },
  });
  await flushPromises();
  await wrapper.get("[id^='settings-inline-']").setValue(true);
  await wrapper.setProps({ workspaceScope: "ui-stale-b" });
  await flushPromises();
  finish({ ...defaultAiSettings(), showInlineModel: true });
  await flushPromises();
  expect(wrapper.emitted("saved")).toBeUndefined();
  expect(
    wrapper.get<HTMLInputElement>("[id^='settings-inline-']").element.checked,
  ).toBe(false);
});

test("recommendations show the current models and thinking without replacing saved preferences", async () => {
  const saved = {
    ...defaultAiSettings(),
    chat: {
      model: "recommended",
      thinking: "recommended" as const,
      catalogRevision: null,
    },
  };
  vi.mocked(getStatus).mockResolvedValue({
    config: { provider: "openai", endpoint: null },
    available: true,
    reason: null,
    selectedModel: "gpt-6.1-sol",
    modelError: null,
    modelInherited: true,
    catalog: { source: "account", models: ["gpt-6.1-sol", "gpt-4o-mini"] },
  });
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === "ai_settings_save"
      ? (args as { settings: unknown }).settings
      : saved,
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "recommended-thinking" },
  });
  await flushPromises();
  expect(
    wrapper.get("[id^='settings-thinking-']").attributes("disabled"),
  ).toBeUndefined();
  expect(
    wrapper
      .get<HTMLButtonElement>("[id^='settings-chat-model-']")
      .attributes("data-value"),
  ).toBe("recommended");
  expect(wrapper.get("[id^='settings-chat-model-']").text()).toBe(
    '⟦settings.ai.recommendedWithValue:{"value":"GPT-6.1 Sol"}⟧',
  );
  expect(wrapper.get("[id^='settings-thinking-']").text()).toBe(
    String.raw`⟦settings.ai.recommendedWithValue:{"value":"\u27e6settings.ai.thinking.medium\u27e7"}⟧`,
  );
  expect(
    wrapper
      .get('[id^=settings-comment-model-] + select option[value="recommended"]')
      .text(),
  ).toBe('⟦settings.ai.recommendedWithValue:{"value":"GPT-4o mini"}⟧');
  await chooseSelect(wrapper, "[id^='settings-thinking-']", "high");
  await flushPromises();
  expect(
    workspaceAiSettings("recommended-thinking").state.settings?.chat,
  ).toEqual({
    model: "recommended",
    thinking: "high",
    catalogRevision: null,
  });
  expect(invoke).toHaveBeenCalledWith(
    "ai_settings_save",
    expect.objectContaining({ chatEdit: { thinkingFor: "gpt-6.1-sol" } }),
  );
  expect(refreshWorkspaceChats).not.toHaveBeenCalled();
});
test("a rejected thinking change remains visible after a catalog notification", async () => {
  const scope = "stale-thinking";
  const initial: Status = {
    config: { provider: "openai", endpoint: null },
    available: true,
    reason: null,
    selectedModel: "gpt-6.1-sol",
    modelError: null,
  };
  vi.mocked(getStatus).mockResolvedValue(initial);
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === "ai_settings_save") {
      vi.mocked(getStatus).mockResolvedValue({
        ...initial,
        selectedModel: "gpt-4o-mini",
      });
      modelsChanged(scope);
      throw "native.ai.model.selectionChanged";
    }
    return {
      ...defaultAiSettings(),
      chat: {
        model: "recommended",
        thinking: "recommended",
        catalogRevision: null,
      },
    };
  });
  const wrapper = mount(AiSettings, { props: { workspaceScope: scope } });
  await flushPromises();
  await chooseSelect(wrapper, "[id^='settings-thinking-']", "high");
  await flushPromises();
  expect(workspaceAiSettings(scope).state.error).toBe(false);
  expect(wrapper.get("dialog[open] [role=alert]").text()).toBe(
    "⟦ai.reviewTheCurrentChoiceOrRetrySaving⟧",
  );
  expect(wrapper.emitted("saved")).toBeUndefined();
});

test("a discovered GPT-6.2 Sol offers verified efforts and displays a legacy Off as Recommended", async () => {
  const model = "gpt-6.2-sol";
  const settings = {
    ...defaultAiSettings(),
    chat: { model, thinking: "off", catalogRevision: null },
  };
  vi.mocked(getStatus).mockResolvedValue({
    config: { provider: "openai", endpoint: null, auth: "oauth" },
    available: true,
    reason: null,
    selectedModel: model,
    modelError: null,
    catalog: {
      source: "account",
      models: [model],
      selectable: [
        {
          id: model,
          contextWindow: 1_050_000,
          maxTokens: 128_000,
          thinkingLevels: ["low", "medium", "high", "xhigh", "max"],
        },
      ],
    },
  });
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === "ai_settings_save"
      ? (args as { settings: unknown }).settings
      : settings,
  );
  const wrapper = mount(AiSettings, {
    props: { workspaceScope: "discovered-thinking" },
  });
  await flushPromises();
  const thinking = wrapper.get<HTMLButtonElement>("[id^='settings-thinking-']");
  expect(thinking.element.disabled).toBe(false);
  expect(thinking.attributes("data-value")).toBe("recommended");
  expect(
    wrapper
      .findAll("[id^='settings-thinking-'] + select option")
      .map((option) => option.attributes("value")),
  ).toEqual(["recommended", "low", "medium", "high", "xhigh", "max"]);
  await chooseSelect(wrapper, "[id^='settings-thinking-']", "max");
  await flushPromises();
  expect(
    workspaceAiSettings("discovered-thinking").state.settings?.chat?.thinking,
  ).toBe("max");
});

test.each(["unsupported", "unknown"] as const)(
  "thinking remains visible and explains %s controls",
  async (state) => {
    vi.mocked(getStatus).mockResolvedValue({
      config: {
        provider: state === "unknown" ? "custom" : "openai",
        endpoint:
          state === "unknown" ? "https://local.example.invalid/v1" : null,
      },
      available: true,
      reason: null,
      selectedModel: "gpt-4o-mini",
      modelError: null,
    });
    vi.mocked(invoke).mockResolvedValue({
      ...defaultAiSettings(),
      chat: {
        model: "gpt-4o-mini",
        thinking: "recommended",
        catalogRevision: null,
      },
    });
    const wrapper = mount(AiSettings, {
      props: { workspaceScope: `thinking-${state}` },
    });
    await flushPromises();
    expect(
      wrapper.get("[id^='settings-thinking-']").attributes("disabled"),
    ).toBeDefined();
    expect(
      wrapper.get("[id^='settings-thinking-']").attributes("aria-describedby"),
    ).toMatch(/^thinking-unavailable-/);
    expect(wrapper.get("[id^='thinking-unavailable-']").text()).toBe(
      `⟦settings.ai.thinking.${state}⟧`,
    );
  },
);
