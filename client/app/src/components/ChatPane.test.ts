import "../ui/popover-test-environment";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { nextTick, shallowReactive, shallowRef } from "vue";
import { closeChats, refreshWorkspaceChats, type ChatState } from "../ai/chat";
import type { ContentReference } from "../files/content-reference";
import { request, workspaceSession, releaseWorkspace } from "../files/sessions";
import ChatPane from "./ChatPane.vue";
import { onboardingSession, retainOnboarding } from "../onboarding/session";
import {
  closeFirstDay,
  loadFirstDay,
  startFirstStepKey,
  type FirstDayRecord,
} from "../onboarding/first-day";
import { newOnboardingRecord } from "../onboarding/types";
import { setupQuestion } from "../onboarding/questions";
import { dictation, noticePresentation } from "../dictation/runtime";
import { guideNavigationKey } from "../user-guide/guide";
import type { PresentationValue } from "../layout/navigation";
import { openInNewTabKey } from "../layout/tab-navigation";
import { paneVisibility } from "../layout/pane-visibility";

const mocks = vi.hoisted(() => ({
  chat: vi.fn(),
  settings: vi.fn(),
  files: vi.fn(),
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("../files/api", () => ({ filesRequest: mocks.files }));
vi.mock("../ai/chat", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../ai/chat")>()),
  workspaceChat: mocks.chat,
}));
vi.mock("../ai/settings", () => ({ workspaceAiSettings: mocks.settings }));
enableAutoUnmount(afterEach);
afterEach(() => {
  vi.unstubAllGlobals();
  closeChats([]);
  closeFirstDay([]);
  releaseWorkspace(workspaceSession("one"));
  retainOnboarding([]);
});
const services = new Map<string, ReturnType<typeof service>>();
const live: ContentReference = {
  kind: "live",
  workspaceId: "one",
  path: "notes/current.md",
  anchorRevision: "a".repeat(40),
};
const historical: ContentReference = {
  kind: "historical",
  workspaceId: "one",
  path: "old.md",
  revision: "a".repeat(40),
};
const settings = {
  state: shallowReactive({
    settings: {
      version: 1,
      chat: { model: "workspace-default", thinking: "off" },
      comment: null,
      generatedComments: false,
      showInlineModel: true,
    },
    loading: false,
    saving: false,
    error: "",
  }),
  refresh: vi.fn(),
  save: vi.fn(),
};
function service() {
  const state = shallowReactive<ChatState>({
    questions: [],
    questionBusy: false,
    ephemeral: false,
    hydrated: true,
    draft: "Shared draft",
    draftSelection: null,
    dictationNotice: null,
    dictationInserted: 0,
    draftAttachments: [],
    draftReferences: [],
    runReferences: [],
    pending: [],
    transcript: [{ role: "user", content: "Earlier message", timestamp: 1 }],
    workBlocks: [],
    toolActivity: [],
    activityComment: "",
    activityError: "",
    attachmentBusy: false,
    title: "Topic",
    messages: [],
    error: "",
    running: false,
    submitting: false,
    unsaved: false,
    selectingModel: false,
    selectionError: "",
    selectionUncertain: false,
    status: {
      config: { provider: "custom", endpoint: "http://localhost:8888/v1" },
      catalog: { source: "manual", models: [] },
      available: true,
      reason: null,
      selectedModel: "conversation-model",
      modelError: null,
    },
  });
  return {
    state,
    refresh: vi.fn().mockResolvedValue(undefined),
    selectThinking: vi.fn(async () => true),
    selectModel: vi.fn(async (model: string | null) => {
      state.status = {
        ...state.status!,
        selectedModel: model ?? "workspace-default",
        modelInherited: model === null,
      };
      return true;
    }),
    inheritModel: vi.fn(async () => {
      state.status = { ...state.status!, selectedModel: "workspace-default" };
      return true;
    }),
    removeReference: vi.fn(async (reference: ContentReference) => {
      state.draftReferences = state.draftReferences.filter(
        (item) => item !== reference,
      );
    }),
    removeAttachment: vi.fn((id: string) => {
      state.draftAttachments = state.draftAttachments.filter(
        (item) => item.id !== id,
      );
    }),
    send: vi.fn(),
    resumeResponse: vi.fn(),
    setDevelopmentMode: vi.fn(async (enabled: boolean) => {
      state.development = enabled ? { version: 2 } : undefined;
    }),
    answerQuestion: vi.fn(),
    retryQuestionAction: vi.fn(),
    abort: vi.fn(),
    recallPending: vi.fn(),
    pickAttachments: vi.fn(),
    attachDroppedFiles: vi.fn(),
    retrySave: vi.fn(),
  };
}
beforeEach(() => {
  dictation.owner = null;
  dictation.busy = false;
  noticePresentation.value = null;
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
  mocks.files.mockReset().mockResolvedValue({
    status: "ok",
    reference: live,
    document: {
      path: "archive/current.md",
      version: { text: "Current", revision: "current" },
      html: "",
      issues: [],
    },
  });
  mocks.invoke.mockReset().mockResolvedValue({ files: [] });
  services.clear();
  mocks.chat.mockReset().mockImplementation((scope: string, id = "legacy") => {
    const key = `${scope}:${id}`;
    if (!services.has(key)) services.set(key, service());
    return services.get(key);
  });
  mocks.settings.mockReset().mockReturnValue(settings);
  settings.save.mockReset();
  settings.refresh.mockReset().mockResolvedValue(undefined);
  settings.state.loading = false;
  settings.state.saving = false;
  settings.state.error = "";
});
test("ending guidance retires its decision controls but preserves ordinary import questions", async () => {
  const session = onboardingSession("one");
  session.state.record = {
    ...newOnboardingRecord(),
    step: "sources",
    conversationId: "topic",
    instructionRevision: "a".repeat(40),
  };
  const chat = service();
  chat.state.questions = [
    { ...setupQuestion("one", "topic")!, status: "pending", timestamp: 1 },
  ];
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane();
  await flushPromises();
  expect(wrapper.find(".question-dock").exists()).toBe(true);
  session.state.record = {
    ...session.state.record!,
    step: "complete",
    entered: true,
  };
  await flushPromises();
  expect(wrapper.find(".question-dock").exists()).toBe(false);
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
  expect(wrapper.findComponent({ name: "ChatComposer" }).props()).toMatchObject(
    { connected: true, modelSelected: true, busy: false },
  );
  await wrapper.get("textarea").trigger("keydown", { key: "Enter" });
  expect(chat.send).toHaveBeenCalled();
  expect(chat.answerQuestion).not.toHaveBeenCalled();
  chat.state.questions = [
    {
      id: "clarification",
      prompt: "Which source folder?",
      status: "pending",
      timestamp: 2,
    },
  ];
  await flushPromises();
  expect(wrapper.get(".question-text").text()).toBe("Which source folder?");
});
test("enqueue acknowledgements disable sending but preserve editable follow-up text", async () => {
  const chat = service();
  chat.state.running = true;
  chat.state.submitting = true;
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane();
  await flushPromises();
  const field = wrapper.get<HTMLTextAreaElement>("textarea");
  await field.setValue("Next follow-up");
  const queue = wrapper.get('button[aria-label="⟦chat.queueSteering⟧"]');
  expect(field.element.readOnly).toBe(false);
  expect(queue.attributes("disabled")).toBeDefined();
  await field.trigger("keydown", { key: "Enter", altKey: true });
  expect(chat.send).not.toHaveBeenCalled();
  chat.state.submitting = false;
  await flushPromises();
  expect(field.element.value).toBe("Next follow-up");
  expect(queue.attributes("disabled")).toBeUndefined();
  await field.trigger("keydown", { key: "Enter", altKey: true });
  expect(chat.send).toHaveBeenCalledExactlyOnceWith("followUp");
});

test("briefly pending sends stay hidden while waiting messages remain recallable after Stop", async () => {
  const chat = service();
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane();
  await flushPromises();
  const message: ChatState["pending"][number] = {
    id: "first",
    kind: "steering",
    state: "pending",
    text: "Shared draft",
    attachments: [],
    references: [live],
    timestamp: 2,
  };
  const pending = wrapper.findComponent({ name: "ChatPending" });
  vi.useFakeTimers();
  try {
    chat.send.mockImplementationOnce(() => {
      chat.state.running = true;
      chat.state.pending = [message];
    });
    await wrapper.get("textarea").trigger("keydown", { key: "Enter" });
    expect(chat.send).toHaveBeenCalledOnce();
    expect(pending.find(".pending").exists()).toBe(false);
    expect(wrapper.find(".pending-references").exists()).toBe(false);
    await vi.advanceTimersByTimeAsync(50);
    chat.state.pending = [];
    await nextTick();

    chat.state.pending = [{ ...message, id: "next", kind: "followUp" }];
    await nextTick();
    await vi.advanceTimersByTimeAsync(200);
    expect(pending.find(".pending").exists()).toBe(false);
    await vi.advanceTimersByTimeAsync(100);
    expect(pending.find(".pending").exists()).toBe(true);
    expect(wrapper.get(".pending-references").text()).toContain(live.path);

    chat.state.running = false;
    await nextTick();
    await pending.get(".edit-pending").trigger("click");
    expect(chat.recallPending).toHaveBeenCalledOnce();
    chat.state.pending = [];
    await nextTick();
    expect(pending.find(".pending").exists()).toBe(false);
    expect(wrapper.find(".pending-references").exists()).toBe(false);
  } finally {
    vi.useRealTimers();
  }
});

test("embedded question choices and written answers share the real draft and full composer", async () => {
  const chat = service();
  chat.state.questions = [
    {
      id: "q",
      prompt: "Where should we begin?",
      suggestions: [{ id: "tasks", label: "Tasks" }],
      status: "pending",
      timestamp: 1,
    },
  ];
  chat.state.status = null;
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane({ embedded: true });
  await flushPromises();
  expect(wrapper.find(".pane-header").exists()).toBe(false);
  expect(wrapper.find(".question-dock .chat-composer").exists()).toBe(true);
  expect(wrapper.find(".question-dock .attach-action").exists()).toBe(true);
  await wrapper.get(".question-options button").trigger("click");
  expect(chat.answerQuestion).toHaveBeenCalledWith({
    questionId: "q",
    choiceId: "tasks",
  });
  expect(chat.state.draft).toBe("Shared draft");
  await wrapper.get("textarea").setValue("My own starting point");
  await wrapper.get("textarea").trigger("keydown", { key: "Enter" });
  expect(chat.answerQuestion).toHaveBeenLastCalledWith({
    questionId: "q",
    text: "My own starting point",
  });
  expect(chat.send).not.toHaveBeenCalled();
  wrapper.unmount();
});

test("a queued visibility event cannot mark a collapsed question as read", async () => {
  const chat = service();
  chat.state.questions = [
    { id: "where", prompt: "Which folder?", status: "pending", timestamp: 1 },
  ];
  const markRead = vi.fn();
  mocks.chat.mockReturnValue({
    ...chat,
    unreadReply: "question:where",
    markRead,
  });
  let reportVisible: () => void;
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(
        private callback: (entries: { isIntersecting: boolean }[]) => void,
      ) {}
      observe() {
        reportVisible = () => this.callback([{ isIntersecting: true }]);
      }
      disconnect() {}
    },
  );
  const wrapper = pane();
  await flushPromises();
  const toggle = wrapper.get<HTMLButtonElement>(".question-disclosure");
  toggle.element.focus();
  const delayed = reportVisible!;
  await toggle.trigger("click");
  delayed();
  expect(markRead).not.toHaveBeenCalled();
  await toggle.trigger("click");
  reportVisible!();
  expect(markRead).toHaveBeenCalledExactlyOnceWith("question:where");
});

test("collapsing a question preserves the draft and attachments, and a new question opens expanded", async () => {
  const chat = service();
  chat.state.questions = [
    {
      id: "first",
      prompt: "Where should we begin?",
      status: "pending",
      timestamp: 1,
    },
  ];
  chat.state.draftAttachments = [
    { id: "note", name: "note.txt", mimeType: "text/plain", size: 4 },
  ];
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane();
  await flushPromises();
  const toggle = wrapper.get(".question-disclosure");
  expect(wrapper.find(".question-summary").exists()).toBe(false);
  const panel = wrapper.get("#" + toggle.attributes("aria-controls"));
  await toggle.trigger("click");
  expect(toggle.attributes("aria-expanded")).toBe("false");
  expect(panel.isVisible()).toBe(false);
  expect(chat.state.draft).toBe("Shared draft");
  expect(chat.state.draftAttachments).toHaveLength(1);
  expect(chat.answerQuestion).not.toHaveBeenCalled();
  await toggle.trigger("click");
  expect(panel.isVisible()).toBe(true);
  await toggle.trigger("click");
  chat.state.questions = [
    { id: "second", prompt: "What next?", status: "pending", timestamp: 2 },
  ];
  await flushPromises();
  expect(toggle.attributes("aria-expanded")).toBe("true");
  expect(panel.isVisible()).toBe(true);
  expect(wrapper.get(".question-text").text()).toBe("What next?");
  expect(chat.state.draft).toBe("Shared draft");
});

test.each([false, true])(
  "question preview opens read-only exact details without answering or changing draft (embedded %s)",
  async (embedded) => {
    const chat = service();
    chat.state.questions = [
      {
        id: "q",
        prompt: "Review?",
        status: "pending",
        timestamp: 1,
        preview: {
          title: "AGENTS.md",
          summary: "Current proposal",
          text: "# Exact recovered proposal\n\nKeep these instructions.",
        },
      },
    ];
    chat.state.draftAttachments = [
      { id: "note", name: "note.txt", mimeType: "text/plain", size: 4 },
    ];
    mocks.chat.mockReturnValue(chat);
    const wrapper = pane({ embedded });
    await flushPromises();
    const calls = mocks.invoke.mock.calls.length;
    await wrapper.get(".question-preview").trigger("click");
    await flushPromises();
    const dialog = wrapper.get<HTMLDialogElement>(".question-preview-dialog");
    expect(dialog.element.open).toBe(true);
    expect(dialog.get("h2").text()).toBe("AGENTS.md");
    expect(dialog.get(".question-preview-summary").text()).toBe(
      "Current proposal",
    );
    expect(dialog.get(".chat-markdown").text()).toContain(
      "Exact recovered proposal",
    );
    expect(dialog.find("textarea").exists()).toBe(false);
    expect(chat.state.draft).toBe("Shared draft");
    expect(chat.state.draftAttachments).toHaveLength(1);
    expect(chat.answerQuestion).not.toHaveBeenCalled();
    expect(chat.send).not.toHaveBeenCalled();
    expect(mocks.invoke.mock.calls).toHaveLength(calls);
    await dialog.get("button").trigger("click");
    expect(wrapper.find(".question-preview-dialog").exists()).toBe(false);
    expect(chat.state.draft).toBe("Shared draft");
    wrapper.unmount();
  },
);

test("offers First Steps only in ready ordinary chats without history", async () => {
  const chat = service();
  chat.state.transcript = [];
  mocks.chat.mockReturnValue(chat);
  const record = {
    stage: "complete",
    context: "",
    showSuggestions: true,
    started: { email: "email-draft" },
  };
  let firstDay = () => ({ revision: "first", record });
  mocks.invoke.mockImplementation(async (command: string) => {
    if (command === "first_day_load") return firstDay();
    if (command === "first_day_has_tasks") return null;
    return { files: [] };
  });
  await loadFirstDay("one");
  const wrapper = mount(ChatPane, {
    props: { workspaceScope: "one", conversationId: "topic", embedded: true },
    global: { provide: { [startFirstStepKey]: vi.fn() } },
  });
  const firstSteps = () => wrapper.find(".first-steps");
  expect(firstSteps().exists()).toBe(true);
  expect(
    firstSteps()
      .findAll(".recommendations [data-first-step]")
      .map((button) => button.attributes("data-first-step")),
  ).toEqual(["workingMethod", "notes"]);
  expect(firstSteps().findAll('[data-first-step="notes"]')).toHaveLength(1);
  expect(firstSteps().get(".more").attributes("aria-expanded")).toBe("false");
  await wrapper.setProps({ conversationId: "email-draft" });
  expect(firstSteps().exists()).toBe(false);
  await wrapper.setProps({ conversationId: "topic" });
  chat.state.development = { version: 2 };
  await nextTick();
  expect(firstSteps().exists()).toBe(false);
  chat.state.development = undefined;
  const status = chat.state.status;
  chat.state.status = null;
  await nextTick();
  expect(firstSteps().exists()).toBe(false);
  chat.state.status = status;
  chat.state.transcript = [
    { role: "user", content: "An earlier message", timestamp: 1 },
  ];
  await nextTick();
  expect(firstSteps().exists()).toBe(false);
  chat.state.transcript = [];
  firstDay = () => ({
    revision: "last",
    record: {
      ...record,
      started: {
        email: "email-draft",
        plugins: "p",
        theme: "t",
        workingMethod: "m",
        taskView: "v",
        documents: "d",
        notes: "n",
        week: "w",
      },
    },
  });
  await loadFirstDay("one");
  await nextTick();
  expect(firstSteps().exists()).toBe(false);
  expect(wrapper.findComponent({ name: "ChatGreeting" }).exists()).toBe(true);
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
});

async function suggestionPane({
  started = {},
  hasTasks = false,
  presentation,
}: {
  started?: FirstDayRecord["started"];
  hasTasks?: boolean | Promise<boolean>;
  presentation?: PresentationValue;
} = {}) {
  const chat = service();
  chat.state.transcript = [];
  services.set("one:topic", chat);
  const record: FirstDayRecord = {
    stage: "complete",
    context: "",
    showSuggestions: true,
    started,
  };
  const update = vi.fn();
  const start = vi.fn();
  mocks.invoke.mockImplementation(async (command, args) => {
    if (command === "first_day_load") return { revision: "initial", record };
    if (command === "first_day_has_tasks") return hasTasks;
    if (command === "first_day_update") return update(args);
    return { files: [] };
  });
  await loadFirstDay("one");
  const wrapper = mount(ChatPane, {
    attachTo: document.body,
    props: {
      workspaceScope: "one",
      conversationId: "topic",
      embedded: true,
      presentation,
    },
    global: { provide: { [startFirstStepKey]: start } },
  });
  await flushPromises();
  return { wrapper, start, update, chat, record };
}

test.each([
  [false, ["captureTask", "notes", "theme"]],
  [true, ["taskView"]],
] as const)(
  "recommends the next steps with saved tasks: %s",
  async (hasTasks, expected) => {
    const { wrapper, start, chat } = await suggestionPane({
      started: { workingMethod: "method" },
      hasTasks,
    });
    const buttons = wrapper.findAll(".recommendations [data-first-step]");
    expect(
      buttons.map((button) => button.attributes("data-first-step")),
    ).toEqual(expected);
    await buttons[0].trigger("click");
    expect(start).toHaveBeenCalledExactlyOnceWith("one", "topic", expected[0]);
    expect(chat.send).not.toHaveBeenCalled();
    expect(wrapper.get("textarea").element.value).toBe("Shared draft");
  },
);

test("a visible chat follows saved task changes even when an older check finishes last", async () => {
  let finish!: (value: boolean) => void;
  const pending = new Promise<boolean>((resolve) => {
    finish = resolve;
  });
  const { wrapper } = await suggestionPane({
    started: { workingMethod: "method" },
    hasTasks: pending,
  });
  const session = workspaceSession("one");
  const path = "Notes.md";
  const text =
    "- [ ] Read <!-- situate-task-id: b5c1a21b-b1b4-4957-b1da-2a6d92cad63a -->";
  const offered = (id: string) =>
    wrapper.find(`[data-first-step="${id}"]`).exists();
  mocks.invoke.mockResolvedValueOnce(true);
  mocks.files.mockResolvedValueOnce({
    status: "saved",
    document: { path, version: { text, revision: "saved" } },
  });
  await request(session, { operation: "create", path, text });
  await flushPromises();
  expect(offered("taskView")).toBe(true);
  finish(false);
  await flushPromises();
  expect(offered("taskView")).toBe(true);
  mocks.invoke.mockResolvedValueOnce(false);
  mocks.files.mockResolvedValueOnce({ status: "ok" });
  await request(session, { operation: "delete", path });
  await flushPromises();
  expect(offered("taskView")).toBe(false);
  expect(offered("captureTask")).toBe(true);
});

test("ignores a task probe completed after switching workspaces", async () => {
  let finish!: (value: boolean) => void;
  const pending = new Promise<boolean>((resolve) => {
    finish = resolve;
  });
  const { wrapper, record } = await suggestionPane({
    started: { workingMethod: "m" },
    hasTasks: pending,
  });
  const other = service();
  other.state.transcript = [];
  services.set("two:topic", other);
  mocks.invoke.mockImplementation(async (command) => {
    if (command === "first_day_load") return { revision: "other", record };
    if (command === "first_day_has_tasks") return true;
    return { files: [] };
  });
  await loadFirstDay("two");
  await wrapper.setProps({ workspaceScope: "two" });
  await flushPromises();
  expect(wrapper.find('[data-first-step="taskView"]').exists()).toBe(true);
  finish(false);
  await flushPromises();
  expect(wrapper.find('[data-first-step="taskView"]').exists()).toBe(true);
  expect(wrapper.find('[data-first-step="captureTask"]').exists()).toBe(false);
});

test.each([
  { hydrated: false },
  { running: true },
  { submitting: true },
  { unsaved: true },
  { error: "native.ai.protocol.providerRejected" },
  { selectionUncertain: true },
  { selectionError: "references.unavailable" },
])(
  "does not offer suggestions while chat is unavailable: %j",
  async (state) => {
    const { wrapper, chat } = await suggestionPane();
    expect(wrapper.find(".first-steps").exists()).toBe(true);
    Object.assign(chat.state, state);
    await nextTick();
    expect(wrapper.find(".first-steps").exists()).toBe(false);
  },
);

test("suppresses suggestions in a context chat and retains that choice in its presentation", async () => {
  const { wrapper } = await suggestionPane({
    presentation: { suppressFirstSteps: true },
  });
  expect(wrapper.find(".first-steps").exists()).toBe(false);
  expect(mocks.invoke).not.toHaveBeenCalledWith(
    "first_day_has_tasks",
    expect.anything(),
  );
  const input = wrapper.get("textarea");
  input.element.setSelectionRange(1, 3);
  await input.trigger("select");
  expect(wrapper.emitted("presentation")!.at(-1)![0]).toMatchObject({
    suppressFirstSteps: true,
    selectionStart: 1,
    selectionEnd: 3,
  });
  await wrapper.setProps({ presentation: { suppressFirstSteps: false } });
  expect(wrapper.find(".first-steps").exists()).toBe(true);
});

test("dismisses a suggestion immediately and focuses the next recommendation", async () => {
  const { wrapper, update, start, record } = await suggestionPane();
  let save!: () => void;
  update.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        save = () =>
          resolve({
            revision: "saved",
            record: { ...record, dismissed: ["workingMethod"] },
          });
      }),
  );
  await wrapper.get(".dismiss-suggestion").trigger("click");
  await flushPromises();
  expect(update).toHaveBeenCalledExactlyOnceWith({
    scope: "one",
    expectedRevision: "initial",
    action: { type: "dismissSuggestion", suggestion: "workingMethod" },
  });
  expect(wrapper.find('[data-first-step="workingMethod"]').exists()).toBe(
    false,
  );
  expect(document.activeElement).toBe(
    wrapper.get('[data-first-step="captureTask"]').element,
  );
  save();
  await flushPromises();
  expect(wrapper.find('[data-first-step="workingMethod"]').exists()).toBe(
    false,
  );
  expect(start).not.toHaveBeenCalled();
});

test("returns to the composer and greeting when the last suggestion is dismissed", async () => {
  const { wrapper, record, update } = await suggestionPane({
    started: {
      workingMethod: "m",
      taskView: "v",
      theme: "t",
      email: "e",
      documents: "d",
      plugins: "p",
    },
  });
  update.mockResolvedValueOnce({
    revision: "saved",
    record: { ...record, dismissed: ["notes"] },
  });
  await wrapper.get(".dismiss-suggestion").trigger("click");
  await flushPromises();
  expect(wrapper.find(".first-steps").exists()).toBe(false);
  expect(wrapper.findComponent({ name: "ChatGreeting" }).exists()).toBe(true);
  expect(document.activeElement).toBe(wrapper.get("textarea").element);
});

test("hides suggestions without dismissing them or changing the draft", async () => {
  const { wrapper, record, update } = await suggestionPane();
  update.mockResolvedValueOnce({
    revision: "hidden",
    record: { ...record, showSuggestions: false },
  });
  await wrapper.get(".first-steps .dismiss").trigger("click");
  await flushPromises();
  expect(update).toHaveBeenCalledExactlyOnceWith({
    scope: "one",
    expectedRevision: "initial",
    action: { type: "showSuggestions", visible: false },
  });
  expect(wrapper.find(".first-steps").exists()).toBe(false);
  expect(document.activeElement).toBe(wrapper.get("textarea").element);
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
});

test.each([
  ['[data-first-step="notes"]', "startFailed"],
  [".dismiss-suggestion", "dismissFailed"],
  [".first-steps .dismiss", "visibilityFailed"],
])(
  "restores suggestions and reports %s failure in a dismissible dialog",
  async (selector, error) => {
    const { wrapper, update, start } = await suggestionPane();
    update.mockRejectedValueOnce(new Error("offline"));
    start.mockRejectedValueOnce(new Error("firstSteps.startFailed"));
    await wrapper.get(selector).trigger("click");
    await flushPromises();
    expect(wrapper.get(".error-dialog [role=alert]").text()).toBe(
      `⟦firstSteps.${error}⟧`,
    );
    await wrapper.get(".error-dialog button[autofocus]").trigger("click");
    expect(wrapper.find(".error-dialog").exists()).toBe(false);
    expect(wrapper.find(selector).exists()).toBe(true);
  },
);

test.each([
  '[data-first-step="notes"]',
  ".dismiss-suggestion",
  ".first-steps .dismiss",
])(
  "a late failure from %s does not interrupt the next chat",
  async (selector) => {
    const { wrapper, start, update } = await suggestionPane();
    let fail!: () => void;
    const pending = new Promise((_, reject) => {
      fail = () => reject(new Error("firstSteps.startFailed"));
    });
    start.mockReturnValueOnce(pending);
    update.mockReturnValueOnce(pending);
    await wrapper.get(selector).trigger("click");
    await flushPromises();
    expect(start.mock.calls.length + update.mock.calls.length).toBe(1);
    await wrapper.setProps({ conversationId: "other" });
    fail();
    await flushPromises();
    expect(wrapper.find(".error-dialog").exists()).toBe(false);
    expect(wrapper.text()).toContain("Earlier message");
  },
);

function pane(props: Record<string, unknown> = {}, stubTranscript = true) {
  const wrapper = mount(ChatPane, {
    attachTo: document.body,
    props: {
      workspaceScope: "one",
      conversationId: "topic",
      embedded: true,
      ...props,
    },
    global: { stubs: { ChatTranscript: stubTranscript, ChatActivity: true } },
  });
  const viewport = wrapper.find(".transcript-scroll");
  if (viewport.exists())
    Object.defineProperties(viewport.element, {
      scrollHeight: { value: 1000, configurable: true },
      clientHeight: { value: 200, configurable: true },
    });
  return wrapper;
}

test("keeps the provider error open if help navigation fails and does not reopen it after returning from help", async () => {
  const chat = service();
  chat.state.error = "native.ai.protocol.providerRejected";
  chat.state.workBlocks = [
    { id: "failed-run", messageCount: 1, outcome: "error" },
  ];
  mocks.chat.mockReturnValue(chat);
  const navigate = vi
    .fn()
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true);
  const openChat = (presentation?: PresentationValue) =>
    mount(ChatPane, {
      props: {
        workspaceScope: "one",
        conversationId: "topic",
        embedded: true,
        presentation,
      },
      global: {
        provide: { [guideNavigationKey]: shallowRef(navigate) },
        stubs: { ChatTranscript: true, ChatActivity: true },
      },
    });
  const wrapper = openChat();
  await flushPromises();
  const help = () => wrapper.get("dialog[open] .situate-button--primary");
  expect(help().text()).toBe("⟦userGuide.openHelp⟧");
  await help().trigger("click");
  await flushPromises();
  expect(wrapper.get("dialog[open]").isVisible()).toBe(true);
  expect(navigate).toHaveBeenLastCalledWith({
    kind: "view",
    viewId: "user-guide",
    contentId: "when-the-ai-provider-cannot-reply",
  });

  await help().trigger("click");
  await flushPromises();
  expect(wrapper.find("dialog[open]").exists()).toBe(false);
  const presentation = wrapper
    .emitted<[PresentationValue]>("presentation")!
    .at(-1)![0];
  wrapper.unmount();
  const restored = openChat(presentation);
  await flushPromises();
  expect(restored.find("dialog[open]").exists()).toBe(false);
  expect(restored.get("textarea").element.value).toBe("Shared draft");
  expect(chat.send).not.toHaveBeenCalled();
});

test("an existing connection that is not selected leaves the conversation readable", async () => {
  const chat = service();
  const saved = chat.state.status!;
  chat.state.status = {
    config: null,
    available: false,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  mocks.chat.mockReturnValue(chat);
  mocks.invoke.mockResolvedValueOnce([saved]);
  const wrapper = pane();
  await flushPromises();
  expect(wrapper.get(".chat-access").text()).toContain("chat.selectConnection");
  expect(wrapper.find(".chat-access h2").exists()).toBe(false);
  expect(
    wrapper.getComponent({ name: "ChatTranscript" }).props(),
  ).toMatchObject({
    messages: [expect.objectContaining({ content: "Earlier message" })],
  });
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
  expect(wrapper.find(".model-picker").exists()).toBe(false);
  expect(wrapper.find("dialog[open]").exists()).toBe(false);
});

test("a saved chat does not show the composer before missing AI access is confirmed", async () => {
  const chat = service();
  const disconnected = {
    config: null,
    available: false,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  chat.state.status = null;
  mocks.chat.mockReturnValue(chat);
  let resolveInventory!: (connections: []) => void;
  const inventory = new Promise<[]>((resolve) => {
    resolveInventory = resolve;
  });
  mocks.invoke.mockImplementation((command: string) =>
    command === "ai_connections" ? inventory : { files: [] },
  );
  const wrapper = pane();

  expect.soft(wrapper.find("textarea").exists()).toBe(false);
  chat.state.status = disconnected;
  await nextTick();
  expect.soft(wrapper.find("textarea").exists()).toBe(false);
  expect(wrapper.text()).not.toContain("chat.noConnection");

  resolveInventory([]);
  await flushPromises();
  expect(wrapper.get(".connection-welcome h2").text()).toContain(
    "chat.noConnection",
  );
  expect(wrapper.find("textarea").exists()).toBe(false);
});

test("switching between saved chats reuses the no-access welcome in development mode", async () => {
  const regular = service();
  regular.state.status = {
    config: null,
    available: false,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  const development = service();
  development.state.status = null;
  development.state.development = { version: 2 };
  services.set("one:topic", regular);
  services.set("one:development", development);
  mocks.invoke.mockImplementation(async (command: string) =>
    command === "ai_connections" ? [] : { files: [] },
  );

  const first = pane();
  await flushPromises();
  const heading = first.get(".connection-welcome h2").text();
  expect(heading).toContain("chat.noConnection");
  first.unmount();

  const second = pane({ conversationId: "development" });
  await vi.dynamicImportSettled();
  await nextTick();
  expect(second.find(".development-mode-label").exists()).toBe(true);
  expect.soft(second.find("textarea").exists()).toBe(false);
  const welcome = second.find(".connection-welcome--compact h2");
  expect.soft(welcome.exists() && welcome.text()).toBe(heading);

  development.state.status = regular.state.status;
  await flushPromises();
  expect.soft(second.find("textarea").exists()).toBe(false);
  expect(second.get(".connection-welcome--compact h2").text()).toBe(heading);
  await second.get(".connection-welcome button").trigger("click");
  expect(second.emitted("navigate")).toEqual([
    [{ kind: "view", viewId: "settings", contentId: "ai" }],
  ]);
  second.unmount();

  const back = pane();
  expect(back.get(".connection-welcome h2").text()).toBe(heading);
  expect(back.find("textarea").exists()).toBe(false);

  const addedConnection = service().state.status;
  mocks.invoke.mockImplementation(async (command: string) =>
    command === "ai_connections" ? [addedConnection] : { files: [] },
  );
  await refreshWorkspaceChats("one");
  await flushPromises();
  expect(back.find(".connection-welcome").exists()).toBe(false);
  expect(back.get(".chat-access").text()).toContain("chat.selectConnection");
});

test("a new chat accepts input and a send while AI access is still being read", async () => {
  const chat = service();
  chat.state.ephemeral = true;
  chat.state.hydrated = false;
  chat.state.transcript = [];
  chat.state.status = null;
  chat.state.draft = "";
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane();

  const draft = wrapper.get<HTMLTextAreaElement>("textarea");
  expect(draft.element.readOnly).toBe(false);
  expect(wrapper.text()).not.toContain("ai.readingAIAccess");
  await draft.setValue("Review the notes");
  await draft.trigger("keydown", { key: "Enter" });
  expect(chat.send).toHaveBeenCalledExactlyOnceWith("steering");
  expect(chat.state.draft).toBe("Review the notes");
});

test("a new chat reports an access read error only after a send attempt", async () => {
  const chat = service();
  chat.state.ephemeral = true;
  chat.state.transcript = [];
  chat.state.status = null;
  chat.state.error = "ai.aiAccessOrConversationHistoryCouldNotBeRead";
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane();
  expect(wrapper.find("dialog[open]").exists()).toBe(false);

  await wrapper.get("textarea").trigger("keydown", { key: "Enter" });
  await flushPromises();
  expect(wrapper.get("dialog[open]").text()).toContain(
    "ai.aiAccessOrConversationHistoryCouldNotBeRead",
  );
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
  expect(chat.send).not.toHaveBeenCalled();
});

test("a failed lookup does not claim there are no connections and the draft survives setup", async () => {
  const chat = service();
  const connected = chat.state.status;
  chat.state.draftReferences = [live];
  const disconnected = {
    config: null,
    available: false,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  chat.state.status = disconnected;
  mocks.chat.mockReturnValue(chat);
  mocks.invoke
    .mockRejectedValueOnce("native.ai.storage.failed")
    .mockResolvedValueOnce([]);
  const wrapper = pane();
  expect(wrapper.find("textarea").exists()).toBe(false);
  await flushPromises();
  expect(wrapper.find(".chat-access").exists()).toBe(false);
  expect(wrapper.get("dialog[open]").text()).toContain("chat.accessReadFailed");
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
  chat.refresh.mockImplementationOnce(async () => {
    chat.state.status = { ...disconnected };
  });
  await wrapper.get("dialog[open] .situate-button--primary").trigger("click");
  await flushPromises();
  expect(wrapper.find("dialog[open]").exists()).toBe(false);
  expect(wrapper.get(".connection-welcome").text()).toContain(
    "chat.noConnection",
  );
  expect(wrapper.text()).not.toContain("Shared draft");
  expect(wrapper.text()).not.toContain(live.path);
  expect(wrapper.find("textarea").exists()).toBe(false);
  expect(chat.state.draft).toBe("Shared draft");
  chat.state.status = connected;
  await flushPromises();
  expect(wrapper.find(".connection-welcome").exists()).toBe(false);
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
  expect(chat.state.draftReferences).toEqual([live]);
  expect(chat.send).not.toHaveBeenCalled();
});

test("a draft with a text attachment is usable without a connection but cannot send", async () => {
  const chat = service();
  chat.state.transcript = [];
  chat.state.draft = "";
  chat.state.draftAttachments = [
    { id: "note", name: "Inbox item", mimeType: "text/plain", size: 15 },
  ];
  chat.state.status = {
    config: null,
    available: false,
    reason: null,
    selectedModel: null,
    modelError: null,
  };
  mocks.chat.mockReturnValue(chat);
  mocks.invoke.mockImplementation(async (command: string) => {
    if (command === "ai_connections") return [];
    if (command === "ai_attachment_preview") return "Source: item-17";
    return { files: [] };
  });
  const wrapper = pane();
  await flushPromises();

  expect(wrapper.get(".connection-welcome").text()).toContain(
    "chat.noConnection",
  );
  const field = wrapper.get<HTMLTextAreaElement>("textarea");
  expect(field.element.value).toBe("");
  await field.setValue("What is the next action?");
  await field.trigger("keydown", { key: "Enter" });
  expect(
    wrapper.get<HTMLButtonElement>('[aria-label="⟦navigation.sendMessage⟧"]')
      .element.disabled,
  ).toBe(true);
  expect(chat.send).not.toHaveBeenCalled();

  await wrapper.get("button.reference-open").trigger("click");
  expect(wrapper.get("dialog[open] pre").text()).toBe("Source: item-17");
  await wrapper.get("dialog[open] button").trigger("click");
  await wrapper.get("button.remove-attachment").trigger("click");
  expect(chat.removeAttachment).toHaveBeenCalledWith("note");
  expect(wrapper.find(".draft-attachment").exists()).toBe(false);
  expect(chat.state.draft).toBe("What is the next action?");
  expect(wrapper.find(".connection-welcome").exists()).toBe(true);
});

test("choosing an attachment returns focus to the draft without sending", async () => {
  const wrapper = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  const button = wrapper.get<HTMLButtonElement>(".attach-action");
  button.element.focus();
  await button.trigger("click");
  await flushPromises();
  expect(chat.pickAttachments).toHaveBeenCalledOnce();
  expect(chat.send).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(wrapper.get("textarea").element);
});

test("the addressed chat accepts a drop without focusing or sending it", async () => {
  const focused = pane();
  const target = pane({ conversationId: "other" });
  await flushPromises();
  focused.get("textarea").element.focus();

  target
    .get(".chat-pane")
    .element.dispatchEvent(
      new CustomEvent("chat-file-drop", { detail: "drop-id" }),
    );
  const owner = services.get("one:other")!;
  expect(owner.attachDroppedFiles).toHaveBeenCalledExactlyOnceWith("drop-id");
  expect(services.get("one:topic")!.attachDroppedFiles).not.toHaveBeenCalled();
  expect(owner.send).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(focused.get("textarea").element);

  await target.setProps({ navigationOpen: true });
  target
    .get(".chat-pane")
    .element.dispatchEvent(
      new CustomEvent("chat-file-drop", { detail: "covered-drop" }),
    );
  expect(owner.attachDroppedFiles).toHaveBeenCalledTimes(1);
});

test("two presentations of one draft show one recovery dialog", async () => {
  const first = pane();
  const second = pane();
  await flushPromises();
  services.get("one:topic")!.state.dictationNotice = "failed";
  await flushPromises();
  expect(document.querySelectorAll("dialog[open]")).toHaveLength(1);
  const shown = first.find("dialog").exists() ? first : second;
  await shown.get("button[autofocus]").trigger("click");
  await flushPromises();
  expect(document.querySelectorAll("dialog[open]")).toHaveLength(0);
  dictation.owner = {
    id: "permission",
    scope: "one",
    conversation: "topic",
    phase: "permission",
  };
  await flushPromises();
  expect(document.querySelectorAll("dialog[open]")).toHaveLength(0);
  expect(dictation.owner?.phase).toBe("permission");
});

test("starting dictation never opens permission guidance", async () => {
  const wrapper = pane();
  dictation.owner = {
    id: "permission",
    scope: "one",
    conversation: "topic",
    phase: "permission",
  };
  await flushPromises();
  expect(document.querySelectorAll("dialog[open]")).toHaveLength(0);

  dictation.owner = { ...dictation.owner, phase: "recording" };
  await flushPromises();
  expect(document.querySelectorAll("dialog[open]")).toHaveLength(0);
  expect(services.get("one:topic")!.state.dictationNotice).toBeNull();
  expect(
    wrapper.getComponent({ name: "ChatComposer" }).props("dictationPhase"),
  ).toBe("recording");
});

test("only plain Enter stops the chat's recording without submitting the draft", async () => {
  const wrapper = pane();
  dictation.owner = {
    id: "recording",
    scope: "one",
    conversation: "topic",
    phase: "recording",
  };
  await flushPromises();
  const field = wrapper.get("textarea").element;
  const pressEnter = (options: KeyboardEventInit = {}) =>
    field.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Enter",
        bubbles: true,
        cancelable: true,
        ...options,
      }),
    );
  for (const options of [
    { isComposing: true },
    { shiftKey: true },
    { altKey: true },
    { ctrlKey: true },
    { metaKey: true },
    { repeat: true },
  ])
    pressEnter(options);
  expect(mocks.invoke).not.toHaveBeenCalledWith(
    "dictation_control",
    expect.anything(),
  );
  expect(pressEnter()).toBe(false);
  expect(mocks.invoke).toHaveBeenCalledWith("dictation_control", {
    action: "stop",
    id: "recording",
  });
  expect(services.get("one:topic")!.send).not.toHaveBeenCalled();
  expect(field.value).toBe("Shared draft");
});

test("dismissing a save failure retains the response and draft until explicit recovery succeeds", async () => {
  const wrapper = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  chat.state.transcript = [
    {
      role: "assistant",
      content: [{ type: "text", text: "Retained response" }],
      usage: {
        input: 0,
        output: 0,
        cacheRead: 0,
        cacheWrite: 0,
        totalTokens: 0,
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
      },
      stopReason: "stop",
      timestamp: 1,
    },
  ];
  chat.state.error = "ai.theConversationCouldNotBeSavedKeepThisWorkspace";
  chat.state.unsaved = true;
  await flushPromises();
  const dialog = () =>
    wrapper.get<HTMLDialogElement>('dialog[aria-labelledby$="-save-title"]');
  expect(dialog().element.open).toBe(true);
  await dialog().get("button[autofocus]").trigger("click");
  await flushPromises();
  expect(dialog().element.open).toBe(false);
  expect(chat.state.unsaved).toBe(true);
  expect(chat.state.transcript[0]!.content).toEqual([
    { type: "text", text: "Retained response" },
  ]);
  await wrapper.get("textarea").setValue("Still editing the draft");
  expect(dialog().element.open).toBe(false);
  expect(chat.state.draft).toBe("Still editing the draft");
  expect(wrapper.get(".save-recovery button").classes()).toContain(
    "situate-button--secondary",
  );
  await wrapper.get(".save-recovery button").trigger("click");
  await flushPromises();
  expect(chat.retrySave).toHaveBeenCalledOnce();
  expect(chat.state.unsaved).toBe(true);
  expect(dialog().element.open).toBe(true);
  chat.retrySave.mockImplementationOnce(() => {
    chat.state.unsaved = false;
    chat.state.error = "";
  });
  await dialog().get("button:not([autofocus])").trigger("click");
  await flushPromises();
  expect(chat.state.unsaved).toBe(false);
  expect(wrapper.find(".save-recovery").exists()).toBe(false);
  expect(wrapper.find('dialog[aria-labelledby$="-save-title"]').exists()).toBe(
    false,
  );
  expect(chat.state.transcript[0]!.content).toEqual([
    { type: "text", text: "Retained response" },
  ]);
  expect(chat.state.draft).toBe("Still editing the draft");
});

test("late save recovery failures remain with their conversation after navigation", async () => {
  const wrapper = pane();
  await flushPromises();
  const first = services.get("one:topic")!;
  first.state.unsaved = true;
  await flushPromises();
  let reject!: (reason: unknown) => void;
  first.retrySave.mockReturnValue(
    new Promise((_resolve, fail) => {
      reject = fail;
    }),
  );
  await wrapper
    .get('dialog[aria-labelledby$="-save-title"] button:not([autofocus])')
    .trigger("click");
  await wrapper.setProps({ conversationId: "other" });
  await flushPromises();
  const other = services.get("one:other")!;
  other.state.unsaved = true;
  other.state.error = "ai.theConversationCouldNotBeSavedKeepThisWorkspace";
  reject("native.ai.model.savedUnavailable");
  await flushPromises();
  const dialog = wrapper.get('dialog[aria-labelledby$="-save-title"]');
  expect(dialog.get('[role="alert"]').text()).toBe(
    "⟦ai.theConversationCouldNotBeSavedKeepThisWorkspace⟧",
  );
  expect(
    dialog.get("button:not([autofocus])").attributes("disabled"),
  ).toBeUndefined();
  expect(other.retrySave).not.toHaveBeenCalled();
  expect(first.state.unsaved).toBe(true);
});

test.each([false, true])(
  "response failures use a dismissible dialog without losing work (development=%s)",
  async (development) => {
    const wrapper = pane();
    await flushPromises();
    const chat = services.get("one:topic")!;
    if (development) Object.assign(chat.state, { development: { version: 2 } });
    await vi.dynamicImportSettled();
    const error = "ai.theResponseFailedCheckAIAccessReconnectIfYour";
    chat.state.error = error;
    await flushPromises();
    const dialog = () =>
      wrapper.get<HTMLDialogElement>('dialog[aria-labelledby$="-error-title"]');
    expect(dialog().element.open).toBe(true);
    expect(dialog().get('[role="alert"]').text()).toBe(`⟦${error}⟧`);
    expect(wrapper.find(".chat-footer > p[role=alert]").exists()).toBe(false);
    await dialog().get("button").trigger("click");
    await flushPromises();
    expect(dialog().element.open).toBe(false);
    expect(chat.state.error).toBe(error);
    expect(chat.state.transcript).toHaveLength(1);
    expect(chat.state.draft).toBe("Shared draft");
    expect(chat.send).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(wrapper.get("textarea").element);
    await wrapper.get("textarea").setValue("Retained new input");
    expect(dialog().element.open).toBe(false);
    chat.state.error = "";
    await flushPromises();
    chat.state.error = error;
    await flushPromises();
    expect(dialog().element.open).toBe(true);
    await dialog().trigger("cancel");
    await flushPromises();
    expect(dialog().element.open).toBe(false);
    expect(chat.state.draft).toBe("Retained new input");
    await wrapper.setProps({ conversationId: "other" });
    await flushPromises();
    expect(
      wrapper.find('dialog[aria-labelledby$="-error-title"]').exists(),
    ).toBe(false);
  },
);

test.each(["response", "dictation"])(
  "a %s failure waits until its pane is shown before opening a dialog",
  async (kind) => {
    const visible = shallowRef(false);
    const wrapper = mount(ChatPane, {
      attachTo: document.body,
      props: { workspaceScope: "one", conversationId: "topic", embedded: true },
      global: { provide: { [paneVisibility]: visible } },
    });
    await flushPromises();
    const state = services.get("one:topic")!.state;
    const error =
      kind === "response"
        ? "ai.theResponseFailedCheckAIAccessReconnectIfYour"
        : "dictation.failed";
    if (kind === "response") state.error = error;
    else state.dictationNotice = "failed";
    await flushPromises();
    expect(wrapper.find("dialog[open]").exists()).toBe(false);

    visible.value = true;
    await flushPromises();
    expect(wrapper.get("dialog[open]").text()).toContain(`⟦${error}⟧`);
  },
);

test("uncertain model readback stays with model-selection recovery", async () => {
  const wrapper = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  Object.assign(chat.state, {
    selectionUncertain: true,
    selectionError: "native.ai.model.savedUnavailable",
    error: "ai.aiAccessOrConversationHistoryCouldNotBeRead",
  });
  await flushPromises();
  expect(wrapper.find('dialog[aria-labelledby$="-error-title"]').exists()).toBe(
    false,
  );
  expect(chat.state.error).toBe(
    "ai.aiAccessOrConversationHistoryCouldNotBeRead",
  );
});

test("load failures do not open a dialog inside hidden conversation content", async () => {
  const wrapper = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  Object.assign(chat.state, {
    loadError: "references.unavailable",
    error: "ai.aiAccessOrConversationHistoryCouldNotBeRead",
  });
  await flushPromises();
  expect(wrapper.find(".chat-load-error").exists()).toBe(true);
  expect(wrapper.find('dialog[aria-labelledby$="-error-title"]').exists()).toBe(
    false,
  );
});

test("save recovery takes precedence over a response error dialog", async () => {
  const wrapper = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  chat.state.error = "ai.theResponseFailedCheckAIAccessReconnectIfYour";
  await flushPromises();
  expect(
    wrapper.get<HTMLDialogElement>('dialog[aria-labelledby$="-error-title"]')
      .element.open,
  ).toBe(true);
  chat.state.unsaved = true;
  chat.state.error = "ai.theConversationCouldNotBeSavedKeepThisWorkspace";
  await flushPromises();
  expect(wrapper.find('dialog[aria-labelledby$="-error-title"]').exists()).toBe(
    false,
  );
  expect(
    wrapper.get<HTMLDialogElement>('dialog[aria-labelledby$="-save-title"]')
      .element.open,
  ).toBe(true);
  expect(wrapper.findAll("dialog[open]")).toHaveLength(1);
});

test("the chat menu blocks a busy switch, then switches modes and restores focus", async () => {
  const chat = service();
  chat.state.running = true;
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane({
    conversationId: "11111111-1111-4111-8111-111111111111",
  });
  const menu = () =>
    wrapper.get('button[aria-label="⟦pluginDevelopment.chatActions⟧"]');
  const switchItem = () => wrapper.get('[role="menuitem"]');
  await menu().trigger("keydown", { key: "ArrowDown" });
  expect(switchItem().attributes("aria-disabled")).toBe("true");
  await switchItem().trigger("click");
  expect(chat.setDevelopmentMode).not.toHaveBeenCalled();

  chat.state.running = false;
  await nextTick();
  expect(switchItem().attributes("aria-disabled")).toBeUndefined();
  await switchItem().trigger("click");
  await vi.dynamicImportSettled();
  await flushPromises();
  expect(chat.setDevelopmentMode).toHaveBeenCalledExactlyOnceWith(true);
  expect(document.activeElement).toBe(menu().element);
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");

  await menu().trigger("keydown", { key: "ArrowUp" });
  const returnItem = wrapper
    .findAll('[role="menuitem"]')
    .find((item) => item.text() === "⟦pluginDevelopment.switchToChat⟧")!;
  await returnItem.trigger("click");
  await flushPromises();
  expect(chat.setDevelopmentMode.mock.calls).toEqual([[true], [false]]);
  expect(document.activeElement).toBe(menu().element);
});

test("an older development fork offers a return to chat", async () => {
  const chat = service();
  chat.state.development = { version: 2 };
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane({ conversationId: "a".repeat(64) });
  await vi.dynamicImportSettled();
  await flushPromises();
  await wrapper
    .get('button[aria-label="⟦pluginDevelopment.chatActions⟧"]')
    .trigger("keydown", { key: "ArrowDown" });
  const item = wrapper
    .findAll('[role="menuitem"]')
    .find((item) => item.text() === "⟦pluginDevelopment.switchToChat⟧")!;
  await item.trigger("click");
  expect(chat.setDevelopmentMode).toHaveBeenCalledExactlyOnceWith(false);
});

test("a failed mode switch keeps the draft and reports the error", async () => {
  const chat = service();
  chat.setDevelopmentMode.mockRejectedValueOnce(
    "pluginDevelopment.modeUnavailable",
  );
  mocks.chat.mockReturnValue(chat);
  const wrapper = pane({
    conversationId: "11111111-1111-4111-8111-111111111111",
  });
  await wrapper
    .get('button[aria-label="⟦pluginDevelopment.chatActions⟧"]')
    .trigger("click");
  await wrapper.get('[role="menuitem"]').trigger("click");
  await flushPromises();
  expect(wrapper.get("dialog[open]").text()).toContain(
    "⟦pluginDevelopment.modeUnavailable⟧",
  );
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
  expect(wrapper.find(".development-mode-label").exists()).toBe(false);
});

test("development shares the live composer, model and transcript", async () => {
  const wrapper = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  Object.assign(chat.state, {
    development: {
      pluginId: "sample",
      draftId: "draft-one",
      originConversationId: "original",
    },
  });
  await vi.dynamicImportSettled();
  await flushPromises();
  expect(wrapper.find(".plugin-development .chat-pane-header").exists()).toBe(
    false,
  );
  expect(wrapper.get(".development-mode-label").text()).toContain(
    "⟦pluginDevelopment.context⟧",
  );
  expect(wrapper.text()).not.toContain("draft-one");
  expect(wrapper.get("textarea").element.value).toBe("Shared draft");
  expect(wrapper.find(".manual-trigger").exists()).toBe(true);
  await wrapper.get(".development-help-trigger").trigger("click");
  expect(wrapper.get(".development-help").text()).toContain(
    "⟦pluginDevelopment.helpScope⟧",
  );
  await wrapper.get(".development-help").trigger("cancel");
  expect(document.activeElement).toBe(
    wrapper.get(".development-help-trigger").element,
  );
  await wrapper.get("textarea").setValue("Keep the real draft");
  expect(chat.state.draft).toBe("Keep the real draft");
  chat.state.running = true;
  await flushPromises();
  await wrapper.get(".stop-action").trigger("click");
  expect(chat.abort).toHaveBeenCalledOnce();
});

test.each([false, true])(
  "load errors preserve visible conversation and draft with recovery actions (development=%s)",
  async (development) => {
    const wrapper = pane();
    await flushPromises();
    const chat = services.get("one:topic")!;
    if (development)
      Object.assign(chat.state, {
        development: {
          pluginId: "sample",
          draftId: "draft-one",
          originConversationId: "original",
        },
      });
    await vi.dynamicImportSettled();
    await flushPromises();
    const composer = wrapper.get("textarea").element;
    Object.assign(chat.state, { loadError: "references.unavailable" });
    await flushPromises();
    expect(wrapper.get(".chat-load-error > span").text()).toBe(
      "⟦references.unavailable⟧",
    );
    expect(wrapper.get(".chat-load-error").findAll("button")).toHaveLength(2);
    expect(wrapper.get(".empty-chat").isVisible()).toBe(true);
    if (development)
      expect(wrapper.get(".development-mode-label").isVisible()).toBe(true);
    expect(chat.state.draft).toBe("Shared draft");
    expect(chat.state.transcript).toHaveLength(1);
    Object.assign(chat.state, { loadError: undefined });
    await flushPromises();
    expect(wrapper.get("textarea").element).toBe(composer);
    expect(chat.refresh).toHaveBeenCalledOnce();
    chat.state.error = "chat.modelUnavailable";
    await flushPromises();
    expect(wrapper.find(".chat-load-error").exists()).toBe(false);
    expect(wrapper.get(".empty-chat").isVisible()).toBe(true);
  },
);

test("active and interrupted work remains visible before any retained message", async () => {
  const wrapper = mount(ChatPane, {
    attachTo: document.body,
    props: { workspaceScope: "one", conversationId: "topic", embedded: true },
    global: { stubs: { ChatActivity: true } },
  });
  await flushPromises();
  const chat = services.get("one:topic")!;
  chat.state.transcript = [];
  chat.state.running = true;
  chat.state.activeWork = {
    id: "work",
    startMessageCount: 0,
    startedAt: performance.now(),
  };
  await flushPromises();
  expect(wrapper.get(".empty-chat").classes()).toContain("has-history");
  expect(wrapper.get('[role="timer"]').isVisible()).toBe(true);
  chat.state.running = false;
  chat.state.activeWork = undefined;
  chat.state.workBlocks = [
    {
      id: "work",
      startMessageCount: 0,
      messageCount: 0,
      outcome: "interrupted",
    },
  ];
  await flushPromises();
  expect(wrapper.find('[role="timer"]').exists()).toBe(false);
  expect(wrapper.get(".work-history-time").text()).toBe("⟦chat.interrupted⟧");
  expect(wrapper.get(".transcript-scroll").isVisible()).toBe(true);
});

test("interruptions stay visible in work history while save and access errors retain recovery", async () => {
  const wrapper = mount(ChatPane, {
    attachTo: document.body,
    props: { workspaceScope: "one", conversationId: "topic", embedded: true },
    global: { stubs: { ChatActivity: true } },
  });
  await flushPromises();
  const chat = services.get("one:topic")!;
  chat.state.workBlocks = [
    {
      id: "work",
      startMessageCount: 0,
      messageCount: 1,
      durationMs: 1200,
      outcome: "error",
    },
  ];
  chat.state.error = "native.ai.response.interrupted";
  await flushPromises();
  expect(wrapper.find(".chat-footer [role=alert]").exists()).toBe(false);
  expect(wrapper.get(".history-failure").text()).toBe(
    "⟦native.ai.response.interrupted⟧",
  );
  expect(
    wrapper.get(".history-failure").element.closest("[hidden]"),
  ).toBeNull();
  expect(wrapper.find(".work-history-toggle").exists()).toBe(false);
  chat.state.error = "native.ai.access.rejected";
  await flushPromises();
  expect(wrapper.get(".chat-footer [role=alert]").text()).toBe(
    "⟦native.ai.access.rejected⟧",
  );
  chat.state.questionActionPending = "question";
  chat.state.error = "native.ai.response.interrupted";
  await flushPromises();
  expect(wrapper.get(".chat-footer [role=alert]").text()).toBe(
    "⟦native.ai.response.interrupted⟧",
  );
  chat.state.unsaved = true;
  chat.state.error = "ai.theConversationCouldNotBeSavedKeepThisWorkspace";
  await flushPromises();
  expect(wrapper.get(".chat-footer [role=alert]").text()).toContain(
    "⟦ai.theConversationCouldNotBeSavedKeepThisWorkspace⟧",
  );
});

test.each([false, true])(
  "continuing an interrupted response keeps the draft (%s fails)",
  async (fails) => {
    const wrapper = pane({}, false);
    await flushPromises();
    const chat = services.get("one:topic")!;
    chat.state.workBlocks = [
      {
        id: "work",
        startMessageCount: 0,
        messageCount: 1,
        outcome: "interrupted",
        issues: [
          {
            kind: "response",
            id: "response",
            error: "native.ai.response.interrupted",
          },
        ],
      },
    ];
    chat.state.error = "native.ai.response.interrupted";
    if (fails)
      chat.resumeResponse.mockRejectedValueOnce("native.ai.turn.inactive");
    await flushPromises();
    const resume = wrapper
      .findAll("button")
      .find((button) => button.text() === "⟦chat.recoveryContinue⟧")!;
    expect(wrapper.find(".chat-footer [role=alert]").exists()).toBe(false);
    await resume.trigger("click");
    await flushPromises();
    expect(chat.resumeResponse).toHaveBeenCalledExactlyOnceWith("work");
    expect(chat.send).not.toHaveBeenCalled();
    expect(wrapper.get("textarea").element.value).toBe("Shared draft");
    expect(wrapper.find(".chat-footer [role=alert]").exists()).toBe(fails);
    if (fails)
      expect(wrapper.get(".chat-footer [role=alert]").text()).toBe(
        "⟦native.ai.turn.inactive⟧",
      );
  },
);

test("returning to a chat focuses the corresponding investigation without sending anything", async () => {
  const wrapper = pane({}, false);
  await flushPromises();
  const chat = services.get("one:topic")!;
  const issue = {
    kind: "action",
    id: "attempt",
    pluginId: "board",
    pluginName: "Board",
    action: "board_update",
    outcome: "failed",
    accessDenied: true,
  } as const;
  chat.state.recoveryFocus = JSON.stringify(["work:work", issue.id]);
  chat.state.workBlocks = [
    {
      id: "work",
      startMessageCount: 0,
      messageCount: 1,
      outcome: "complete",
      issues: [issue],
    },
  ];
  await flushPromises();
  const trigger = wrapper.get<HTMLButtonElement>("[data-recovery-key]");
  await vi.waitFor(() => expect(document.activeElement).toBe(trigger.element));
  expect(chat.state.recoveryFocus).toBeUndefined();
  expect(wrapper.get(".work-issue").text()).toContain(
    "⟦chat.recoveryAccessDenied⟧",
  );
  await trigger.trigger("click");
  expect(wrapper.emitted("investigate")).toEqual([[issue, "work:work", false]]);
  expect(chat.send).not.toHaveBeenCalled();
});

test("a recorded executor disconnect does not duplicate its unconfirmed action in a dialog", async () => {
  const wrapper = mount(ChatPane, {
    attachTo: document.body,
    props: { workspaceScope: "one", conversationId: "topic", embedded: true },
    global: { stubs: { ChatActivity: true } },
  });
  await flushPromises();
  const chat = services.get("one:topic")!;
  chat.state.workBlocks = [
    {
      id: "work",
      startMessageCount: 0,
      messageCount: 1,
      durationMs: 1200,
      outcome: "cancelled",
      issues: [
        {
          kind: "action",
          id: "attempt",
          pluginId: "board",
          pluginName: "Board",
          action: "board_update",
          outcome: "unconfirmed",
          accessDenied: false,
        },
      ],
    },
  ];
  chat.state.error = "executor-disconnected";
  await flushPromises();
  expect(wrapper.get(".work-issue").text()).toContain(
    "⟦chat.recoveryActionUnconfirmed",
  );
  expect(wrapper.find(".chat-footer [role=alert]").exists()).toBe(false);

  chat.state.error = "native.ai.access.rejected";
  await flushPromises();
  expect(wrapper.get(".chat-footer [role=alert]").text()).toBe(
    "⟦native.ai.access.rejected⟧",
  );
});

test("development welcome and navigation remain available around a load error", async () => {
  const wrapper = pane({ showNavigation: true });
  await flushPromises();
  const chat = services.get("one:topic")!;
  Object.assign(chat.state, {
    development: {
      pluginId: "sample",
      draftId: "draft-one",
      originConversationId: "original",
    },
  });
  chat.state.transcript = [];
  await vi.dynamicImportSettled();
  await flushPromises();
  expect(wrapper.text()).toContain("⟦pluginDevelopment.welcome⟧");
  Object.assign(chat.state, { loadError: "references.unavailable" });
  await flushPromises();
  const navigation = wrapper.get(
    '.chat-corner-start button[aria-label="⟦navigation.openNavigation⟧"]',
  );
  expect(navigation.isVisible()).toBe(true);
  await navigation.trigger("click");
  expect(wrapper.emitted("openNavigation")).toHaveLength(1);
});

test("new plugin notices appear in an empty chat without replacing or sending its composer", async () => {
  const wrapper = mount(ChatPane, {
    attachTo: document.body,
    props: { workspaceScope: "one", conversationId: "topic", embedded: true },
    global: { stubs: { ChatActivity: true } },
  });
  await flushPromises();
  const chat = services.get("one:topic")!;
  chat.state.transcript = [];
  await flushPromises();
  const composer = wrapper.get("textarea").element;
  composer.focus();
  composer.setSelectionRange(2, 5);
  const notice = { id: "notice-one", pluginName: "Reading list", timestamp: 3 };
  Object.assign(chat.state, {
    pluginNotices: [notice],
    pluginNoticeAnnouncement: notice,
  });
  await flushPromises();
  expect(wrapper.get("[role=note]").isVisible()).toBe(true);
  expect(wrapper.get("[aria-live=polite][role=status]").text()).toContain(
    "⟦chat.pluginAvailable",
  );
  expect(wrapper.get("textarea").element).toBe(composer);
  expect(document.activeElement).toBe(composer);
  expect(composer.selectionStart).toBe(2);
  expect(chat.send).not.toHaveBeenCalled();
  expect(chat.state.draft).toBe("Shared draft");
  await wrapper.setProps({ conversationId: "other" });
  await flushPromises();
  expect(wrapper.find("[role=note]").exists()).toBe(false);
  expect(wrapper.get("[aria-live=polite][role=status]").text()).toBe("");
});

test("embedded panes omit standalone landmarks and titles but select their explicit conversation", async () => {
  const embedded = pane();
  await flushPromises();
  expect(mocks.chat).toHaveBeenCalledWith("one", "topic");
  expect(embedded.find("main").exists()).toBe(false);
  expect(embedded.find(".pane-header").exists()).toBe(false);
  expect(embedded.find("h1").exists()).toBe(false);
  const standalone = pane({ embedded: false, conversationId: undefined });
  await flushPromises();
  expect(standalone.find("main").exists()).toBe(true);
  expect(standalone.get("h1").text()).toBe("Topic");
  expect(services.has("one:legacy")).toBe(true);
});
test("two views share draft and model but retain independent scroll and caret on remount", async () => {
  const first = pane({
    presentation: {
      scrollTop: 110,
      selectionStart: 1,
      selectionEnd: 4,
      selectionDirection: "backward",
    },
  });
  const second = pane({
    presentation: { scrollTop: 320, selectionStart: 6, selectionEnd: 6 },
  });
  await flushPromises();
  expect(first.get(".transcript-scroll").element.scrollTop).toBe(110);
  expect(second.get(".transcript-scroll").element.scrollTop).toBe(320);
  expect(first.get("textarea").element.selectionStart).toBe(1);
  await first.get("textarea").setValue("Changed shared draft");
  await flushPromises();
  expect(second.get("textarea").element.value).toBe("Changed shared draft");
  expect(second.get("textarea").element.selectionStart).toBe(6);
  await first.get(".manual-trigger").trigger("click");
  await first.get("dialog input").setValue("other-model");
  await first.get("dialog form").trigger("submit");
  await flushPromises();
  expect(
    second.get(".manual-trigger").attributes("aria-description"),
  ).toContain("other-model");
  expect(settings.save).not.toHaveBeenCalled();
  first.get(".transcript-scroll").element.scrollTop = 180;
  await first.get(".transcript-scroll").trigger("scroll");
  first.get("textarea").element.setSelectionRange(2, 5, "forward");
  await first.get("textarea").trigger("select");
  const presentation = first.emitted("presentation")!.at(-1)![0];
  expect(presentation).toMatchObject({
    scrollTop: 180,
    selectionStart: 2,
    selectionEnd: 5,
    selectionDirection: "forward",
  });
  expect(second.get(".transcript-scroll").element.scrollTop).toBe(320);
  first.unmount();
  const restored = pane({ presentation });
  await flushPromises();
  expect(restored.get(".transcript-scroll").element.scrollTop).toBe(180);
  expect(restored.get("textarea").element.selectionEnd).toBe(5);
});
test("navigating a moved Git reference preserves the original anchor in presentation", async () => {
  const wrapper = pane();
  await flushPromises();
  const reference: ContentReference = {
    kind: "live",
    workspaceId: "one",
    path: "notes/data.txt",
    anchorRevision: "a".repeat(40),
  };
  services.get("one:topic")!.state.draftReferences = [reference];
  mocks.files.mockResolvedValue({
    status: "ok",
    reference,
    document: {
      path: "archive/data.txt",
      version: { text: "Updated", revision: "new-content" },
      html: "",
      issues: [],
    },
  });
  await flushPromises();
  await wrapper.get(".draft-references .reference-open").trigger("click");
  await vi.waitFor(() =>
    expect(wrapper.emitted("navigate")).toEqual([
      [
        { kind: "view", viewId: "files", contentId: "archive/data.txt" },
        { reference },
      ],
    ]),
  );
  expect(mocks.files).toHaveBeenCalledExactlyOnceWith({
    workspaceId: "one",
    operation: "openExternal",
    reference,
  });
});

test.each(["external", "text", "failed"] as const)(
  "opening a linked workspace file handles the %s result",
  async (result) => {
    const wrapper = pane({}, false);
    await flushPromises();
    services.get("one:topic")!.state.transcript = [
      {
        role: "assistant",
        content: [
          {
            type: "toolCall",
            id: "linked-file",
            name: "link_file",
            arguments: { path: live.path },
          },
        ],
        stopReason: "toolUse",
        timestamp: 1,
        usage: null,
      },
      {
        role: "toolResult",
        toolName: "link_file",
        toolCallId: "linked-file",
        timestamp: 1,
        content: [],
        isError: false,
        details: { reference: live },
      },
    ];
    if (result === "external") mocks.files.mockResolvedValue({ status: "ok" });
    if (result === "failed")
      mocks.files.mockResolvedValue({ status: "deleted" });
    await flushPromises();

    const link = wrapper.get(".imported-file");
    expect(link.text()).toBe(live.path);
    expect(mocks.files).not.toHaveBeenCalled();
    await link.trigger("click");
    await flushPromises();

    expect(mocks.files).toHaveBeenCalledExactlyOnceWith({
      workspaceId: "one",
      operation: "openExternal",
      reference: live,
    });
    expect(wrapper.emitted("navigate")).toEqual(
      result === "text"
        ? [
            [
              {
                kind: "view",
                viewId: "files",
                contentId: "archive/current.md",
              },
              { reference: live },
            ],
          ]
        : undefined,
    );
    if (result === "failed")
      expect(wrapper.get('[role="alert"]').text()).toBe(
        "⟦native.files.external.openFailed⟧",
      );
    else expect(wrapper.find('[role="alert"]').exists()).toBe(false);
  },
);

test.each(["messages", "notices"])(
  "new %s follow only a view already at the end",
  async (kind) => {
    const resized: (() => void)[] = [];
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) =>
      frames.push(callback),
    );
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
        constructor(callback: () => void) {
          resized.push(callback);
        }
      },
    );
    const first = pane({ presentation: { scrollTop: 100 } });
    const second = pane({ presentation: { scrollTop: 800 } });
    await flushPromises();
    let contentHeight = 1000;
    for (const wrapper of [first, second])
      Object.defineProperties(wrapper.get(".transcript-scroll").element, {
        scrollHeight: { get: () => contentHeight },
        clientHeight: { value: 200 },
      });
    for (const notify of resized) notify();
    for (const frame of frames.splice(0)) frame(0);
    const chat = services.get("one:topic")!;
    if (kind === "messages")
      chat.state.transcript = [
        ...chat.state.transcript,
        { role: "user", content: "More", timestamp: 2 },
      ];
    else
      Object.assign(chat.state, {
        pluginNotices: [
          { id: "new", pluginName: "Reading list", timestamp: 2 },
        ],
      });
    contentHeight = 1200;
    await flushPromises();
    for (const notify of resized) notify();
    for (const frame of frames.splice(0)) frame(0);
    expect(first.get(".transcript-scroll").element.scrollTop).toBe(100);
    expect(second.get(".transcript-scroll").element.scrollTop).toBe(1000);
  },
);
test("reference chips navigate live and historical targets, remove only drafts and never send", async () => {
  const wrapper = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  chat.state.draftReferences = [live, historical];
  Object.assign(chat.state, { runReferences: [historical] });
  chat.state.pending = [
    {
      id: "queued",
      kind: "followUp",
      state: "pending",
      text: "Next",
      attachments: [],
      references: [live],
      timestamp: 2,
    },
  ];
  await flushPromises();
  expect(wrapper.get(".submitted-references .reference-open").text()).toContain(
    "old.md",
  );
  expect(
    wrapper.find(".submitted-references .remove-attachment").exists(),
  ).toBe(false);
  const buttons = wrapper.findAll(".draft-references .reference-open");
  await buttons[0]!.trigger("click");
  await vi.waitFor(() => expect(wrapper.emitted("navigate")).toHaveLength(1));
  await buttons[1]!.trigger("click");
  expect(wrapper.emitted("navigate")).toEqual([
    [
      { kind: "view", viewId: "files", contentId: "archive/current.md" },
      { reference: live },
    ],
    [
      {
        kind: "view",
        viewId: "files",
        contentId: historical.path,
        revision: historical.revision,
      },
    ],
  ]);
  expect(wrapper.find(".pending-references .remove-attachment").exists()).toBe(
    false,
  );
  await wrapper.get(".draft-references .remove-attachment").trigger("click");
  await flushPromises();
  expect(chat.removeReference).toHaveBeenCalledWith(live);
  expect(wrapper.findAll(".draft-references .draft-attachment")).toHaveLength(
    1,
  );
  expect(chat.send).not.toHaveBeenCalled();
});
test.each([
  ["method", ".situate/working-method.md"],
  ["about", ".situate-context-12345678-1234-4234-8234-123456789abc.md"],
])(
  "labels and opens the %s reference in workspace context instead of an external application",
  async (kind, path) => {
    workspaceSession("one").aboutPath =
      ".situate-context-12345678-1234-4234-8234-123456789abc.md";
    const reference = { ...live, path };
    const chat = service();
    chat.state.draftReferences = [reference];
    mocks.chat.mockReturnValue(chat);
    mocks.files.mockResolvedValue({
      status: "ok",
      reference,
      document: { path },
    });
    const openTab = vi.fn();
    const wrapper = mount(ChatPane, {
      props: { workspaceScope: "one", conversationId: "topic", embedded: true },
      global: { provide: { [openInNewTabKey]: openTab } },
    });
    const chip = wrapper.get(".draft-references .reference-open");
    expect(chip.text()).toContain(`⟦workspaceContext.${kind}⟧`);
    expect(chip.text()).not.toContain(path);
    const target = { kind: "view", viewId: "settings", contentId: "context" };
    await chip.trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(wrapper.emitted("navigate")).toEqual([
      [target, { workspaceDocument: kind }],
    ]);
    await chip.trigger("mousedown", { button: 1 });
    await flushPromises();
    expect(openTab).toHaveBeenCalledExactlyOnceWith(target, {
      workspaceDocument: kind,
    });
    expect(mocks.files).not.toHaveBeenCalledWith(
      expect.objectContaining({ operation: "openExternal" }),
    );
    await wrapper.get(".draft-references .remove-attachment").trigger("click");
    expect(chat.removeReference).toHaveBeenCalledWith(reference);
  },
);

test("a description from another workspace opens as the referenced file", async () => {
  const wrapper = pane();
  workspaceSession("one").aboutPath =
    ".situate-context-12345678-1234-4234-8234-123456789abc.md";
  const path = ".situate-context-37eefda8-07a1-4ab9-a59c-101796c0d0dd.md";
  const reference = { ...live, path };
  services.get("one:topic")!.state.draftReferences = [reference];
  mocks.files.mockResolvedValue({
    status: "ok",
    reference,
    document: { path },
  });
  await flushPromises();
  const chip = wrapper.get(".draft-references .reference-open");
  expect(chip.text()).toContain(path);
  await chip.trigger("click");
  await flushPromises();
  expect(wrapper.emitted("navigate")).toEqual([
    [{ kind: "view", viewId: "files", contentId: path }, { reference }],
  ]);
});

test("an unresolved reference cannot navigate to a replacement at its old path", async () => {
  const wrapper = pane();
  await flushPromises();
  services.get("one:topic")!.state.draftReferences = [live];
  mocks.files.mockRejectedValue("references.unavailable");
  await flushPromises();
  await wrapper.get(".reference-open").trigger("click");
  await vi.waitFor(() =>
    expect(wrapper.get("[role=alert]").text()).toBe("⟦references.unavailable⟧"),
  );
  expect(wrapper.emitted("navigate")).toBeUndefined();
  expect(wrapper.find(".draft-references .draft-attachment").exists()).toBe(
    true,
  );
});

test("a reference lookup cannot navigate a pane after its conversation changes", async () => {
  let finish!: (reply: unknown) => void;
  mocks.files.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const wrapper = pane();
  await flushPromises();
  services.get("one:topic")!.state.draftReferences = [live];
  await flushPromises();
  await wrapper.get(".reference-open").trigger("click");
  await vi.waitFor(() => expect(mocks.files).toHaveBeenCalledOnce());
  await wrapper.setProps({ conversationId: "other" });
  finish({
    status: "ok",
    reference: live,
    document: {
      path: live.path,
      version: { text: "Current", revision: "current" },
      html: "",
      issues: [],
    },
  });
  await flushPromises();
  expect(wrapper.emitted("navigate")).toBeUndefined();
});

test("failed reference removal retains the chip and reports the localized failure", async () => {
  const wrapper = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  chat.state.draftReferences = [live];
  chat.removeReference.mockRejectedValueOnce(
    new Error("references.unavailable"),
  );
  await flushPromises();
  await wrapper.get(".draft-references .remove-attachment").trigger("click");
  await flushPromises();
  expect(wrapper.find(".draft-references .draft-attachment").exists()).toBe(
    true,
  );
  expect(wrapper.get("[role=alert]").text()).toBe("⟦references.unavailable⟧");
});

test("workspace default action preserves loading guards and shared model identity", async () => {
  const first = pane();
  const second = pane();
  await flushPromises();
  const chat = services.get("one:topic")!;
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
  await first.get(".manual-trigger").trigger("click");
  await first.get("dialog form button").trigger("click");
  await flushPromises();
  expect(chat.selectModel).toHaveBeenCalledWith(null);
  expect(
    second.get(".manual-trigger").attributes("aria-description"),
  ).toContain("workspace-default");
  chat.state.selectingModel = true;
  await flushPromises();
  expect(first.get(".manual-trigger").attributes("disabled")).toBeDefined();
  chat.state.selectingModel = false;
  settings.state.loading = true;
  await flushPromises();
  expect(first.get(".manual-trigger").attributes("disabled")).toBeDefined();
  expect(settings.save).not.toHaveBeenCalled();
});
