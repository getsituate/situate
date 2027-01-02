import "@situate/localization/onboarding";
import { t, type MessageKey } from "@situate/localization";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { reactive, shallowReactive } from "vue";
import type { FirstDaySnapshot, FirstDayStage } from "./first-day";
import type { Status } from "../ai/api";
import { newOnboardingRecord } from "./types";
import ChatModelPicker from "../ai/ChatModelPicker.vue";
import OnboardingHost from "./OnboardingHost.vue";
import OnboardingView from "./OnboardingView.vue";

const mock = vi.hoisted(() => ({
  details: vi.fn(),
  saveWorkspace: vi.fn(),
  loadFirstDay: vi.fn(),
  updateFirstDay: vi.fn(),
  check: vi.fn(),
  deviceCheck: vi.fn(),
  update: vi.fn(),
  retry: vi.fn(),
  restore: vi.fn(),
  start: vi.fn(),
  support: vi.fn(),
  enter: vi.fn(),
  abort: vi.fn(),
  chatState: {
    running: false,
    questions: [] as { id: string; status: string; context: unknown }[],
    unsaved: false,
    questionBusy: false,
    attachmentBusy: false,
    dictating: false,
    questionActionPending: undefined as string | undefined,
  },
  model: vi.fn(),
  getStatus: vi.fn<() => Promise<Status>>(),
  listen:
    vi.fn<
      (
        name: string,
        listener: (event: { payload: string }) => void,
      ) => Promise<() => void>
    >(),
  state: { record: null as unknown, loading: false },
}));
vi.mock("../workspaces/api", async (original) => ({
  ...(await original<typeof import("../workspaces/api")>()),
  setupDetails: mock.details,
  updateSetupWorkspace: mock.saveWorkspace,
}));
vi.mock("./first-day", async (original) => ({
  ...(await original<typeof import("./first-day")>()),
  loadFirstDay: mock.loadFirstDay,
  updateFirstDay: mock.updateFirstDay,
}));
vi.mock("./session", () => ({
  currentOnboarding: () => ({ state: mock.state }),
  onboardingSession: () => ({
    state: mock.state,
    load: async () => {},
    flush: async () => {},
    update: mock.update,
    retry: mock.retry,
  }),
}));
vi.mock("./model-check", () => ({ checkModelAccess: mock.deviceCheck }));
vi.mock("./agent", () => ({
  checkSetupAccess: mock.check,
  restoreSetupConversation: mock.restore,
  startSetupConversation: mock.start,
  enterSetupApp: mock.enter,
  recoverSetupQuestion: vi.fn(),
  continueSetupSupport: mock.support,
}));
vi.mock("../layout/runtime", () => ({ workspaceUi: vi.fn() }));
vi.mock("../window-events", () => ({ listenInWindow: mock.listen }));
vi.mock("../ai/api", () => ({
  getStatus: mock.getStatus,
  selectChatModel: mock.model,
}));
const connectedStatus: Status = {
  available: true,
  config: { provider: "openai", endpoint: null },
  selectedModel: "test-model",
  modelError: null,
  reason: null,
};
vi.mock("../ai/chat", () => ({
  workspaceChat: () => ({ state: mock.chatState, abortAndWait: mock.abort }),
}));
vi.mock("../dictation/runtime", () => ({
  ownsDictation: () => mock.chatState.dictating,
}));
vi.mock("../ai/AiSetup.vue", () => ({ default: { template: "<div />" } }));
vi.mock("../ai/ChatModelPicker.vue", () => ({
  default: {
    props: ["appearance", "saving", "selectModel", "status"],
    template:
      '<div class="picker" :data-appearance="appearance" :aria-disabled="saving"><button v-if="selectModel" data-alternate-model @click="selectModel(\'alternate-model\')">Alternate model</button></div>',
  },
}));
vi.mock("../components/ChatPane.vue", () => ({
  default: { template: "<div />" },
}));
vi.mock("../files/RenderedFile.vue", () => ({
  default: { template: "<div />" },
}));
vi.mock("./OnboardingView.vue", () => ({
  default: {
    props: [
      "canContinueSupport",
      "busy",
      "error",
      "access",
      "connected",
      "firstDayStage",
    ],
    emits: ["action"],
    template:
      '<div><template v-if="access"><slot name="access" /><slot name="access-actions" /></template><slot v-else-if="firstDayStage" name="first-day" /><slot v-else name="start-recovery" /><button data-support :disabled="busy || !canContinueSupport" @click="$emit(\'action\', \'support\')">Continue</button><button data-finish :disabled="busy" @click="$emit(\'action\', \'finish\')">Finish setup</button><slot name="notices" /></div>',
  },
}));
enableAutoUnmount(afterEach);
afterEach(() => vi.unstubAllGlobals());
beforeEach(() => {
  vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", true);
  vi.resetAllMocks();
  mock.details.mockResolvedValue({
    name: "Test",
    parent: { id: "notes", display: "/Notes", name: "Notes" },
    accent: "cobalt",
    revision: "v1",
  });
  mock.getStatus.mockResolvedValue(connectedStatus);
  mock.listen.mockResolvedValue(() => {});
  mock.restore.mockResolvedValue(null);
  mock.retry.mockResolvedValue(undefined);
  mock.support.mockResolvedValue({ completion: Promise.resolve() });
  mock.chatState = reactive({
    running: false,
    questions: [],
    unsaved: false,
    questionBusy: false,
    attachmentBusy: false,
    dictating: false,
    questionActionPending: undefined,
  });
  mock.state = shallowReactive({
    record: { ...newOnboardingRecord(), step: "access" },
    loading: false,
  });
  mock.update.mockImplementation(async (patch) =>
    Object.assign(mock.state.record!, patch),
  );
});
it("skips device setup for usable local access without restarting onboarding", async () => {
  mock.state.record = null;
  const wrapper = await host("device");
  expect(wrapper.emitted("device-done")).toEqual([["test-workspace"]]);
  expect(mock.deviceCheck).not.toHaveBeenCalled();
  expect(mock.loadFirstDay).not.toHaveBeenCalled();
  expect(mock.restore).not.toHaveBeenCalled();
});

it("checks a device connection without writing portable progress and allows retry", async () => {
  mock.state.record = null;
  mock.getStatus.mockResolvedValueOnce({
    ...connectedStatus,
    selectedModel: null,
  });
  mock.model.mockResolvedValue(connectedStatus);
  mock.deviceCheck.mockRejectedValueOnce(
    new Error("onboarding.modelCheckFailed"),
  );
  const wrapper = await host("device");
  await wrapper.get("[data-alternate-model]").trigger("click");
  await flushPromises();
  await button(wrapper, "onboarding.access.check").trigger("click");
  await flushPromises();
  expect(wrapper.emitted("device-done")).toBeUndefined();
  await button(wrapper, "onboarding.access.retry").trigger("click");
  await flushPromises();
  expect(mock.deviceCheck).toHaveBeenCalledTimes(2);
  expect(wrapper.emitted("device-done")).toEqual([["test-workspace"]]);
  expect(mock.check).not.toHaveBeenCalled();
  expect(mock.update).not.toHaveBeenCalled();
  expect(mock.updateFirstDay).not.toHaveBeenCalled();
});

it("ignores a late reply after stopping a device check and allows manual use", async () => {
  mock.state.record = null;
  mock.getStatus.mockResolvedValueOnce({
    ...connectedStatus,
    selectedModel: null,
  });
  mock.model.mockResolvedValue(connectedStatus);
  let reply!: () => void;
  mock.deviceCheck.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        reply = resolve;
      }),
  );
  const wrapper = await host("device");
  await wrapper.get("[data-alternate-model]").trigger("click");
  await flushPromises();
  await button(wrapper, "onboarding.access.check").trigger("click");
  await flushPromises();
  await button(wrapper, "onboarding.access.cancel").trigger("click");
  expect(mock.deviceCheck.mock.calls[0][1].aborted).toBe(true);
  reply();
  await flushPromises();
  expect(wrapper.emitted("device-done")).toBeUndefined();
  await button(wrapper, "onboarding.device.skip").trigger("click");
  expect(wrapper.emitted("device-done")).toEqual([["test-workspace"]]);
});

it("offers manual use after a failed device status read without treating it as missing access", async () => {
  mock.getStatus.mockRejectedValueOnce(new Error("native.ai.storage.failed"));
  const wrapper = await host("device");
  expect(wrapper.emitted("device-done")).toBeUndefined();
  await button(wrapper, "onboarding.device.skip").trigger("click");
  expect(wrapper.emitted("device-done")).toEqual([["test-workspace"]]);
  expect(mock.deviceCheck).not.toHaveBeenCalled();
});

async function host(flow?: "legacy" | "firstDay" | "device") {
  const wrapper = mount(OnboardingHost, {
    props: {
      scope: "test-workspace",
      flow,
      workspaceName: "Test",
      workspacePath: "/synthetic",
    },
  });
  await flushPromises();
  return wrapper;
}
function button(wrapper: Awaited<ReturnType<typeof host>>, text: MessageKey) {
  return wrapper.findAll("button").find((item) => item.text() === t(text))!;
}
it("blocks onboarding input and its reader during recovery preparation", async () => {
  const wrapper = await host();
  await wrapper.setProps({ inert: true });
  expect(
    wrapper.findComponent(OnboardingView).attributes("inert"),
  ).toBeDefined();
  expect(wrapper.get("dialog").attributes("inert")).toBeDefined();
  await wrapper.setProps({ inert: false });
  expect(
    wrapper.findComponent(OnboardingView).attributes("inert"),
  ).toBeUndefined();
  expect(wrapper.get("dialog").attributes("inert")).toBeUndefined();
});
it("lets users change the model after a failed chat start without losing setup input", async () => {
  mock.state.record = {
    ...newOnboardingRecord(),
    step: "method",
    description: "Review open tasks on Friday",
  };
  mock.start
    .mockRejectedValueOnce(new Error("native.ai.model.chooseCatalog"))
    .mockResolvedValueOnce({ id: "setup" });
  mock.check.mockResolvedValue(undefined);
  mock.model.mockResolvedValue({
    available: true,
    config: { provider: "openai" },
    selectedModel: "alternate-model",
  });
  const wrapper = await host();
  const view = wrapper.getComponent(OnboardingView);
  view.vm.$emit("action", "start");
  await flushPromises();
  expect(view.props("access")).toBe(false);

  await button(wrapper, "onboarding.access.change").trigger("click");
  expect(view.props("access")).toBe(true);
  await wrapper.get("[data-alternate-model]").trigger("click");
  await flushPromises();
  expect(mock.model).toHaveBeenCalledWith("test-workspace", "alternate-model");
  await button(wrapper, "onboarding.access.check").trigger("click");
  await flushPromises();
  expect(view.props("access")).toBe(false);
  expect(mock.start).toHaveBeenCalledOnce();
  expect(mock.state.record).toMatchObject({
    step: "method",
    description: "Review open tasks on Friday",
  });

  view.vm.$emit("action", "start");
  await flushPromises();
  expect(mock.start).toHaveBeenCalledTimes(2);
  expect(view.props("error")).toBeUndefined();
});
it("refreshes model availability for this workspace and unsubscribes on unmount", async () => {
  const stop = vi.fn();
  mock.listen.mockResolvedValue(stop);
  const wrapper = await host();
  const view = wrapper.getComponent(OnboardingView);
  expect(view.props("connected")).toBe(true);
  expect(mock.listen).toHaveBeenCalledWith(
    "ai-models-changed",
    expect.any(Function),
  );
  const catalogChanged = mock.listen.mock.calls[0]![1];

  catalogChanged({ payload: "different-workspace" });
  await flushPromises();
  expect(mock.getStatus).toHaveBeenCalledOnce();

  mock.getStatus.mockResolvedValueOnce({
    ...connectedStatus,
    selectedModel: null,
  });
  catalogChanged({ payload: "test-workspace" });
  await flushPromises();
  expect(view.props("connected")).toBe(false);

  catalogChanged({ payload: "" });
  await flushPromises();
  expect(view.props("connected")).toBe(true);
  expect(mock.check).not.toHaveBeenCalled();
  wrapper.unmount();
  expect(stop).toHaveBeenCalledOnce();
});
it.each([false, true])(
  "catalog retry recovers once with a notification listener: %s",
  async (listening) => {
    if (!listening)
      mock.listen.mockRejectedValueOnce(new Error("listener unavailable"));
    mock.getStatus.mockResolvedValueOnce({
      ...connectedStatus,
      selectedModel: null,
      catalog: { source: "unknown", models: [] },
    });
    const wrapper = await host();
    const picker = wrapper.getComponent(ChatModelPicker);
    expect(picker.props("status")?.catalog?.source).toBe("unknown");
    const refreshed: Status = {
      ...connectedStatus,
      catalog: { source: "account", models: ["test-model"] },
    };
    mock.getStatus.mockResolvedValue(refreshed);
    if (listening) mock.listen.mock.calls[0]![1]({ payload: "test-workspace" });
    picker.vm.$emit("catalog-refreshed");
    await flushPromises();
    expect(picker.props("status")?.catalog).toEqual(refreshed.catalog);
    expect(wrapper.getComponent(OnboardingView).props("connected")).toBe(true);
    expect(mock.getStatus).toHaveBeenCalledTimes(2);
  },
);

it("keeps the last selection and reports a failed model refresh", async () => {
  const wrapper = await host();
  const failure = new Error("Catalog refresh failed");
  mock.getStatus.mockRejectedValueOnce(failure);
  mock.listen.mock.calls[0]![1]({ payload: "test-workspace" });
  await flushPromises();
  const view = wrapper.getComponent(OnboardingView);
  expect(view.props("error")).toBe(failure);
  expect(view.props("connected")).toBe(true);
});
it("does not let a slow model refresh replace a newer model selection", async () => {
  const wrapper = await host();
  let finishRefresh!: (status: Status) => void;
  mock.getStatus.mockReturnValueOnce(
    new Promise((resolve) => {
      finishRefresh = resolve;
    }),
  );
  mock.listen.mock.calls[0]![1]({ payload: "test-workspace" });
  mock.model.mockResolvedValueOnce({
    ...connectedStatus,
    selectedModel: "alternate-model",
  });
  await wrapper.get("[data-alternate-model]").trigger("click");
  await flushPromises();
  expect(mock.model).toHaveBeenCalledWith("test-workspace", "alternate-model");
  finishRefresh({ ...connectedStatus, selectedModel: null });
  await flushPromises();
  expect(wrapper.getComponent(OnboardingView).props("connected")).toBe(true);
});
it("refreshes native onboarding progress when a pending decision arrives before the run ends", async () => {
  mock.restore.mockResolvedValue({ id: "setup" });
  await host();
  mock.retry.mockClear();
  mock.chatState.running = true;
  mock.chatState.questions.push({
    id: "native-question",
    status: "pending",
    context: { kind: "onboarding" },
  });
  await flushPromises();
  expect(mock.retry).toHaveBeenCalledOnce();
});
it("routes explicit support continuation to the retained setup without approving free text", async () => {
  mock.restore.mockResolvedValue({ id: "setup" });
  mock.state.record = {
    ...newOnboardingRecord(),
    step: "sources",
    conversationId: "setup",
    instructionRevision: "a".repeat(40),
  };
  mock.chatState.questions = [
    {
      id: "answered-import",
      status: "answered",
      context: { kind: "onboarding" },
    },
  ];
  const wrapper = await host();
  expect(mock.support).not.toHaveBeenCalled();
  mock.chatState.running = true;
  await flushPromises();
  expect(wrapper.get("[data-support]").attributes("disabled")).toBeDefined();
  mock.chatState.running = false;
  await flushPromises();
  expect(wrapper.get("[data-support]").attributes("disabled")).toBeUndefined();
  await wrapper.get("[data-support]").trigger("click");
  await flushPromises();
  expect(mock.support).toHaveBeenCalledWith(
    "test-workspace",
    mock.state.record,
    expect.any(AbortSignal),
  );
  expect(mock.update).not.toHaveBeenCalled();
  mock.chatState.questions.push({
    id: "source-question",
    status: "pending",
    context: undefined,
  });
  await flushPromises();
  expect(wrapper.get("[data-support]").attributes("disabled")).toBeDefined();
});
it("can finish during a pending support answer and retains late failures without cancelling work", async () => {
  mock.restore.mockResolvedValue({ id: "setup" });
  mock.state.record = {
    ...newOnboardingRecord(),
    step: "sources",
    conversationId: "setup",
    instructionRevision: "a".repeat(40),
  };
  let reject!: (cause: Error) => void;
  const completion = new Promise<void>((_resolve, fail) => {
    reject = fail;
  });
  mock.support.mockImplementationOnce(async () => {
    mock.chatState.running = true;
    return { completion };
  });
  const wrapper = await host();
  await wrapper.get("[data-support]").trigger("click");
  await flushPromises();
  expect(mock.chatState.running).toBe(true);
  expect(wrapper.get("[data-support]").attributes("disabled")).toBeDefined();
  expect(wrapper.get("[data-finish]").attributes("disabled")).toBeUndefined();
  await wrapper.get("[data-finish]").trigger("click");
  await flushPromises();
  expect(mock.enter).toHaveBeenCalledExactlyOnceWith(
    "test-workspace",
    expect.any(AbortSignal),
  );
  expect(wrapper.emitted("enter")).toHaveLength(1);
  expect(mock.support).toHaveBeenCalledOnce();
  expect(mock.abort).not.toHaveBeenCalled();
  const failure = new Error("onboarding.responseFailed");
  reject(failure);
  await flushPromises();
  expect(wrapper.getComponent(OnboardingView).props("error")).toBe(failure);
});
it.each(["attachmentBusy", "dictating"] as const)(
  "disables support during %s without blocking app entry",
  async (field) => {
    mock.restore.mockResolvedValue({ id: "setup" });
    mock.state.record = {
      ...newOnboardingRecord(),
      step: "sources",
      conversationId: "setup",
      instructionRevision: "a".repeat(40),
    };
    const wrapper = await host();
    mock.chatState[field] = true;
    await flushPromises();
    expect(wrapper.get("[data-support]").attributes("disabled")).toBeDefined();
    expect(wrapper.get("[data-finish]").attributes("disabled")).toBeUndefined();
    await wrapper.get("[data-support]").trigger("click");
    expect(mock.support).not.toHaveBeenCalled();
    mock.chatState[field] = false;
    await flushPromises();
    expect(
      wrapper.get("[data-support]").attributes("disabled"),
    ).toBeUndefined();
  },
);
it("keeps a stable inline status through checking, failure, retry and confirmed success", async () => {
  let reject!: (error: Error) => void;
  mock.check.mockImplementationOnce(
    () =>
      new Promise((_resolve, fail) => {
        reject = fail;
      }),
  );
  const wrapper = await host();
  expect(wrapper.get(".picker").attributes("data-appearance")).toBe("field");
  const region = wrapper.get('[role="status"]').element;
  expect(region.textContent).toBe("");
  await button(wrapper, "onboarding.access.check").trigger("click");
  await flushPromises();
  expect(wrapper.get('[role="status"]').text()).toBe(
    t("onboarding.access.checking"),
  );
  expect(wrapper.get(".picker").attributes("aria-disabled")).toBe("true");
  reject(new Error("Raw provider internals"));
  await flushPromises();
  expect(wrapper.get('[role="status"]').element).toBe(region);
  expect(wrapper.get('[role="status"]').text()).toBe(
    t("onboarding.access.failure"),
  );
  expect(wrapper.text()).not.toContain("Raw provider internals");
  expect(mock.update).not.toHaveBeenCalled();
  let saved!: () => void;
  mock.update.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        saved = resolve;
      }),
  );
  mock.check.mockResolvedValueOnce(undefined);
  await button(wrapper, "onboarding.access.retry").trigger("click");
  await flushPromises();
  expect(wrapper.get('[role="status"]').text()).toBe(
    t("onboarding.access.success"),
  );
  expect(wrapper.get('[role="status"]').element).toBe(region);
  saved();
  await flushPromises();
  expect(mock.check).toHaveBeenCalledTimes(2);
});
it("stops the exact check and offers an explicit retry without reporting a failed or successful reply", async () => {
  mock.check.mockImplementation(
    (_scope, signal: AbortSignal) =>
      new Promise((_resolve, reject) => {
        signal.addEventListener("abort", () => reject(signal.reason), {
          once: true,
        });
      }),
  );
  const wrapper = await host();
  await button(wrapper, "onboarding.access.check").trigger("click");
  await flushPromises();
  await button(wrapper, "onboarding.access.cancel").trigger("click");
  await flushPromises();
  expect(mock.check.mock.calls[0][1].aborted).toBe(true);
  expect(wrapper.get('[role="status"]').text()).toBe(
    t("onboarding.access.cancelled"),
  );
  expect(button(wrapper, "onboarding.access.retry").exists()).toBe(true);
  expect(mock.update).not.toHaveBeenCalled();
});

function snapshot(
  stage: FirstDayStage,
  context = "",
  revision = "one",
): FirstDaySnapshot {
  return {
    revision,
    verified: stage !== "access",
    record: { stage, context, showSuggestions: true, started: {} },
  };
}

it.each([{ entered: true }, { step: "complete" }])(
  "opens established legacy workspaces without replaying setup: %o",
  async (progress) => {
    mock.state.record = { ...newOnboardingRecord(), ...progress };
    const wrapper = await host("legacy");
    expect(wrapper.emitted("enter-first-day")).toEqual([[false]]);
    expect(mock.getStatus).not.toHaveBeenCalled();
    expect(mock.restore).not.toHaveBeenCalled();
    expect(mock.loadFirstDay).not.toHaveBeenCalled();
  },
);

it("offers creation or the workspace list without changing unfinished legacy progress", async () => {
  const wrapper = await host("legacy");
  expect(wrapper.get("h1").text()).toBe(
    t("onboarding.firstDay.legacy.heading"),
  );
  await button(wrapper, "onboarding.firstDay.legacy.workspaces").trigger(
    "click",
  );
  expect(wrapper.emitted("workspaces")).toHaveLength(1);
  await button(wrapper, "onboarding.firstDay.legacy.create").trigger("click");
  expect(wrapper.emitted("create-workspace")).toHaveLength(1);
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
  expect(mock.update).not.toHaveBeenCalled();
  expect(mock.updateFirstDay).not.toHaveBeenCalled();
  expect(mock.restore).not.toHaveBeenCalled();
});

it("retries a failed first-day load and opens completed setup offline without a finale", async () => {
  mock.getStatus.mockResolvedValue({ ...connectedStatus, available: false });
  mock.loadFirstDay
    .mockRejectedValueOnce(new Error("firstSteps.readFailed"))
    .mockResolvedValueOnce(snapshot("complete"));
  const wrapper = await host("firstDay");
  expect(wrapper.text()).toContain(t("onboarding.loadFailed"));
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
  await button(wrapper, "onboarding.retry").trigger("click");
  await flushPromises();
  expect(wrapper.emitted("enter-first-day")).toEqual([[false]]);
  expect(wrapper.find(".picker").exists()).toBe(false);
  expect(mock.check).not.toHaveBeenCalled();
  expect(mock.retry).not.toHaveBeenCalled();
});

it("requires local verification before resuming saved examples and reports failures only in the dialog", async () => {
  mock.loadFirstDay.mockResolvedValue({
    ...snapshot("plugins"),
    verified: false,
  });
  mock.check.mockRejectedValueOnce(new Error("Provider details"));
  const wrapper = await host("firstDay");
  expect(mock.check).not.toHaveBeenCalled();
  await button(wrapper, "onboarding.access.check").trigger("click");
  await flushPromises();
  expect(wrapper.get(".error-dialog [role=alert]").text()).toBe(
    t("onboarding.access.failure"),
  );
  expect(wrapper.get("[role=status]").text()).toBe("");
  expect(wrapper.text()).not.toContain("Provider details");
  expect(mock.updateFirstDay).not.toHaveBeenCalled();
  await button(wrapper, "errorRecovery.dismiss").trigger("click");
  expect(wrapper.find(".error-dialog").exists()).toBe(false);
  expect(wrapper.emitted("dismiss-notice")).toHaveLength(1);

  mock.updateFirstDay.mockResolvedValueOnce(snapshot("plugins"));
  await button(wrapper, "onboarding.access.retry").trigger("click");
  await flushPromises();
  expect(mock.check).toHaveBeenCalledTimes(2);
  expect(mock.updateFirstDay).toHaveBeenCalledExactlyOnceWith(
    "test-workspace",
    "one",
    { type: "verified" },
  );
  expect(wrapper.get("h1").text()).toBe(
    t("onboarding.firstDay.examples.recipes.title"),
  );
  expect(mock.update).not.toHaveBeenCalled();
  expect(mock.restore).not.toHaveBeenCalled();
});

it("reviews the workspace and returns through verified access without a second check", async () => {
  mock.loadFirstDay.mockResolvedValue(snapshot("overview"));
  const wrapper = await host("firstDay");
  await button(wrapper, "onboarding.back").trigger("click");
  await flushPromises();
  await button(wrapper, "onboarding.back").trigger("click");
  await flushPromises();
  expect(wrapper.get<HTMLInputElement>("#workspace-name").element.value).toBe(
    "Test",
  );
  expect(wrapper.get<HTMLInputElement>("#workspace-parent").element.value).toBe(
    "/Notes/Test",
  );
  expect(
    wrapper.get<HTMLInputElement>('input[value="cobalt"]').element.checked,
  ).toBe(true);
  await wrapper.get("#workspace-create").trigger("submit");
  await flushPromises();
  expect(mock.saveWorkspace).not.toHaveBeenCalled();
  mock.updateFirstDay.mockResolvedValueOnce(snapshot("overview"));
  await button(wrapper, "onboarding.continue").trigger("click");
  await flushPromises();
  expect(wrapper.get("h1").text()).toBe(
    t("onboarding.firstDay.examples.note.title"),
  );
  expect(mock.check).not.toHaveBeenCalled();
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
});

it("saves both directions through the examples and returns to the saved description", async () => {
  mock.loadFirstDay.mockResolvedValue(snapshot("overview", "My work"));
  const wrapper = await host("firstDay");
  for (let i = 0; i < 3; i++) {
    await button(wrapper, "onboarding.continue").trigger("click");
  }
  expect(mock.updateFirstDay).not.toHaveBeenCalled();
  for (const [action, stage] of [
    ["onboarding.continue", "plugins"],
    ["onboarding.continue", "about"],
    ["onboarding.back", "plugins"],
    ["onboarding.back", "overview"],
    ["onboarding.firstDay.skip", "about"],
    ["onboarding.back", "plugins"],
    ["onboarding.firstDay.skip", "about"],
  ] as const) {
    mock.updateFirstDay.mockResolvedValueOnce(snapshot(stage, "My work"));
    await button(wrapper, action).trigger("click");
    await flushPromises();
    expect(mock.updateFirstDay).toHaveBeenLastCalledWith(
      "test-workspace",
      "one",
      { type: "navigate", stage },
    );
    expect(wrapper.get("h1").text()).toBe(
      t(
        (
          {
            about: "onboarding.firstDay.about.heading",
            overview: "onboarding.firstDay.examples.calendar.title",
            plugins: "onboarding.firstDay.examples.recipes.title",
          } as const
        )[stage],
      ),
    );
    if (stage === "about")
      expect(wrapper.get("textarea").element.value).toBe("My work");
  }
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
});

it("flushes edits before completing setup and waits for confirmation before first entry", async () => {
  mock.loadFirstDay.mockResolvedValue(snapshot("about"));
  let confirm!: (snapshot: FirstDaySnapshot) => void;
  const saved = new Promise<FirstDaySnapshot>((resolve) => {
    confirm = resolve;
  });
  mock.updateFirstDay
    .mockResolvedValueOnce(snapshot("about", "Design", "two"))
    .mockReturnValueOnce(saved);
  const wrapper = await host("firstDay");
  await wrapper.get("textarea").setValue("Design");
  await wrapper.get("form").trigger("submit");
  await flushPromises();
  expect(mock.updateFirstDay.mock.calls).toEqual([
    ["test-workspace", "one", { type: "context", context: "Design" }],
    ["test-workspace", "two", { type: "complete", context: "Design" }],
  ]);
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
  expect(wrapper.get("textarea").element.readOnly).toBe(true);
  confirm(snapshot("complete", "Design", "three"));
  await flushPromises();
  expect(wrapper.emitted("enter-first-day")).toEqual([[true]]);
});

it("does not enter after leaving while a completion write is still pending", async () => {
  mock.loadFirstDay.mockResolvedValue(snapshot("about"));
  let confirm!: (snapshot: FirstDaySnapshot) => void;
  mock.updateFirstDay.mockImplementationOnce(
    () =>
      new Promise<FirstDaySnapshot>((resolve) => {
        confirm = resolve;
      }),
  );
  const wrapper = await host("firstDay");
  await wrapper.get("form").trigger("submit");
  await flushPromises();
  expect(mock.updateFirstDay).toHaveBeenCalledExactlyOnceWith(
    "test-workspace",
    "one",
    { type: "complete", context: "" },
  );
  const leaving = wrapper.vm.cancelAndWait();
  confirm(snapshot("complete"));
  await leaving;
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
});

it("opens without replaying the finale if a failed completion was already saved", async () => {
  mock.loadFirstDay
    .mockResolvedValueOnce(snapshot("about"))
    .mockResolvedValueOnce(snapshot("complete", "", "two"));
  mock.updateFirstDay.mockRejectedValueOnce(new Error("firstSteps.readFailed"));
  const wrapper = await host("firstDay");
  await wrapper.get("form").trigger("submit");
  await flushPromises();
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
  expect(wrapper.get(".error-dialog [role=alert]").text()).toBe(
    t("firstSteps.readFailed"),
  );
  await button(wrapper, "errorRecovery.dismiss").trigger("click");
  await wrapper.get("form").trigger("submit");
  await flushPromises();
  expect(wrapper.emitted("enter-first-day")).toEqual([[false]]);
  expect(mock.updateFirstDay).toHaveBeenCalledOnce();
});

it("reports a legacy entry notice separately from the retained setup", async () => {
  const wrapper = await host("legacy");
  await wrapper.setProps({ notice: new Error("onboarding.loadFailed") });
  expect(wrapper.get(".error-dialog [role=alert]").text()).toBe(
    t("onboarding.loadFailed"),
  );
  expect(wrapper.getComponent(OnboardingView).props("error")).toBeUndefined();
  await button(wrapper, "errorRecovery.dismiss").trigger("click");
  expect(wrapper.emitted("dismiss-notice")).toHaveLength(1);
  await wrapper.setProps({ notice: undefined });
  expect(wrapper.find(".error-dialog").exists()).toBe(false);
});

it("returns to access when the model check expires during completion", async () => {
  mock.loadFirstDay.mockResolvedValue(snapshot("about", "Design"));
  mock.updateFirstDay.mockRejectedValueOnce("onboarding.modelCheckFailed");
  const wrapper = await host("firstDay");
  await wrapper.get("form").trigger("submit");
  await flushPromises();
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
  expect(wrapper.get(".error-dialog [role=alert]").text()).toBe(
    t("onboarding.access.failure"),
  );
  await button(wrapper, "errorRecovery.dismiss").trigger("click");
  mock.updateFirstDay.mockResolvedValueOnce(snapshot("about", "Design"));
  await button(wrapper, "onboarding.access.retry").trigger("click");
  await flushPromises();
  expect(wrapper.get("textarea").element.value).toBe("Design");
});

it.each(["about", "complete"] as const)(
  "keeps a conflicting draft until explicit reload of %s progress",
  async (stage) => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      mock.loadFirstDay
        .mockResolvedValueOnce(snapshot("about"))
        .mockResolvedValue(snapshot(stage, "Other edit", "two"));
      mock.updateFirstDay.mockRejectedValue(
        new Error("native.onboarding.storage.conflict"),
      );
      const wrapper = await host("firstDay");
      await wrapper.get("textarea").setValue("Local draft");
      await vi.advanceTimersByTimeAsync(200);
      expect(wrapper.get(".error-dialog [role=alert]").text()).toBe(
        t("onboarding.firstDay.about.conflict"),
      );
      expect(wrapper.get("textarea").element.value).toBe("Local draft");
      expect(wrapper.emitted("enter-first-day")).toBeUndefined();
      await button(wrapper, "onboarding.firstDay.about.reload").trigger(
        "click",
      );
      await flushPromises();
      expect(wrapper.find(".error-dialog").exists()).toBe(false);
      expect(mock.updateFirstDay).toHaveBeenCalledOnce();
      if (stage === "complete")
        expect(wrapper.emitted("enter-first-day")).toEqual([[false]]);
      else expect(wrapper.get("textarea").element.value).toBe("Other edit");
    } finally {
      vi.useRealTimers();
    }
  },
);

it("saves pending first-day edits when leaving without completing setup", async () => {
  mock.loadFirstDay.mockResolvedValue(snapshot("about"));
  mock.updateFirstDay.mockResolvedValue(snapshot("about", "Pending"));
  const wrapper = await host("firstDay");
  await wrapper.get("textarea").setValue("Pending");
  await wrapper.vm.cancelAndWait();
  expect(mock.updateFirstDay).toHaveBeenCalledExactlyOnceWith(
    "test-workspace",
    "one",
    { type: "context", context: "Pending" },
  );
  expect(wrapper.emitted("enter-first-day")).toBeUndefined();
});
