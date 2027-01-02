import { webcrypto } from "node:crypto";
import { beforeEach, afterEach, expect, test, vi } from "vitest";
import { flushPromises } from "@vue/test-utils";
import {
  workspaceChat,
  workspaceChatConnections,
  workspaceConversations,
  workspaceChatActivity,
  refreshWorkspaceChats,
  saveChatDrafts,
  abortWorkspaceChats,
  closeChats,
  discardUnsentChat,
} from "./chat";
import type {
  ConversationAction,
  ConversationSnapshot,
  ConversationInput,
} from "./native-conversation";
import type { ConversationRecord } from "./conversation-record";
import type { AssistantMessage } from "./contracts";
import { emptyRuntime } from "./queue-runtime";
import { watchEffect } from "vue";
import { recoveryState, resetIncidents } from "../errors/runtime";
import { workspaceAiSettings } from "./settings";
import { onboardingSession, retainOnboarding } from "../onboarding/session";
import { newOnboardingRecord } from "../onboarding/types";
import { setupQuestion } from "../onboarding/questions";
import { chatSound } from "../sounds/runtime";
vi.mock("../sounds/runtime", () => ({ chatSound: vi.fn() }));
const mock = vi.hoisted(() => ({
  invoke: vi.fn(),
  dictation: vi.fn(),
  channels: [] as { onmessage: (value: unknown) => void }[],
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: mock.invoke,
  Channel: class {
    onmessage = (_value: unknown) => {};
    constructor() {
      mock.channels.push(this);
    }
  },
}));
vi.mock("../dictation/runtime", () => ({
  ownsDictation: mock.dictation,
  pendingDictation: vi.fn(),
}));
const snapshots = new Map<string, ConversationSnapshot>();
const subscriptions = new Map<
  string,
  { onmessage: (value: unknown) => void }[]
>();
const actions = new Set<string>();
const selection = new Map<string, string | null>();
const status = {
  available: true,
  config: {
    provider: "custom",
    endpoint: "https://example.invalid",
    connectionId: "connection",
  },
  selectedModel: "chosen",
  modelError: null,
  reason: null,
};
const key = (scope: string, conversation: string) => `${scope}/${conversation}`;
const copy = <T>(value: T): T => JSON.parse(JSON.stringify(value));
function ensure(scope = "scope", conversation = "chat") {
  const identity = key(scope, conversation);
  let value = snapshots.get(identity);
  if (!value) {
    value = {
      version: 1,
      generation: identity,
      position: 0,
      record: {
        version: 2,
        id: conversation,
        title: "Chat",
        revision: 0,
        messages: [],
        draft: "",
        runtime: emptyRuntime(),
      },
      phase: "idle",
      error: null,
      taskActive: false,
    };
    snapshots.set(identity, value);
  }
  return value;
}
function publish(value: ConversationSnapshot) {
  value.position++;
  value.record.revision++;
  for (const channel of subscriptions.get(value.generation) ?? [])
    channel.onmessage({
      version: 1,
      subscription: "fixture-subscription",
      generation: value.generation,
      position: value.position,
      type: "snapshot",
      snapshot: copy(value),
    });
}
function finish(scope = "scope", conversation = "chat", text = "Finished") {
  const snapshot = ensure(scope, conversation);
  const message: AssistantMessage = {
    role: "assistant",
    timestamp: 2,
    content: [{ type: "text", text }],
    usage: {
      input: null,
      output: 1,
      cacheRead: null,
      cacheWrite: null,
      totalTokens: null,
      cost: {
        input: null,
        output: null,
        cacheRead: null,
        cacheWrite: null,
        total: null,
      },
    },
    stopReason: "stop",
  };
  snapshot.record.messages.push(message);
  snapshot.taskActive = false;
  snapshot.phase = "idle";
  const run = snapshot.record.runtime?.runs.at(-1);
  if (run) {
    run.state = "completed";
    run.endedAt = 2;
  }
  publish(snapshot);
}
function setDraft(record: ConversationRecord, input: ConversationInput) {
  record.draft = input.text;
  record.runtime ??= emptyRuntime();
  record.runtime.draftAttachments = input.attachments;
  record.runtime.draftReferences = input.references;
}
async function native(
  command: string,
  args: Record<string, unknown> = {},
): Promise<unknown> {
  const scope = args.scope as string,
    conversation = args.conversation as string;
  if (command === "ai_status" || command === "ai_preview_conversation_status")
    return {
      ...status,
      selectedModel:
        selection.get(key(scope, conversation)) ?? status.selectedModel,
    };
  if (
    command === "ai_select_conversation_model" ||
    command === "ai_select_conversation_thinking"
  ) {
    if (command.endsWith("model"))
      selection.set(key(scope, conversation), args.model as string | null);
    return { ...status, selectedModel: args.model ?? status.selectedModel };
  }
  if (command === "ai_conversations")
    return [...snapshots]
      .filter(([id]) => id.startsWith(`${scope}/`))
      .map(([, snapshot]) => ({
        id: snapshot.record.id,
        title: snapshot.record.title,
        revision: snapshot.record.revision,
        replyEntryId: snapshot.replyEntryId ?? undefined,
      }));
  if (command === "ai_conversation_read") {
    if (
      Object.keys(args).some((key) => !["scope", "conversation"].includes(key))
    )
      throw new Error("Unexpected read argument");
    const existing = snapshots.get(key(scope, conversation));
    if (!existing) throw new Error("missing");
    return copy(existing.record);
  }
  if (command === "ai_create_conversation") {
    const value = ensure(scope, args.id as string);
    const initial = (args.initial ?? {}) as {
      draft?: string;
      attachments?: ConversationInput["attachments"];
      references?: ConversationInput["references"];
      development?: ConversationRecord["development"];
      developmentPaused?: boolean;
      recoveredDraft?: boolean;
    };
    if (
      Object.keys(initial).some(
        (key) =>
          ![
            "draft",
            "attachments",
            "references",
            "development",
            "developmentPaused",
            "recoveredDraft",
          ].includes(key),
      )
    )
      throw new Error("Unexpected initial conversation argument");
    Object.assign(value.record, {
      title: args.title,
      draft: initial.draft ?? "",
      ...(initial.development ? { development: initial.development } : {}),
      runtime: {
        ...emptyRuntime(),
        draftAttachments: initial.attachments ?? [],
        ...(initial.references?.length
          ? { draftReferences: initial.references }
          : {}),
      },
    });
    const stored = copy(value.record);
    if (initial.developmentPaused) delete value.record.development;
    return stored;
  }
  if (command === "ai_attachment_pick" || command === "ai_attachment_drop")
    return {
      attachments: [
        {
          id: "selected-attachment",
          name: "report.pdf",
          size: 67,
          mimeType: "text/plain",
        },
      ],
      references: [
        {
          kind: "live",
          workspaceId: scope,
          path: "files/report.xlsx",
          anchorRevision: "a".repeat(40),
        },
      ],
      failed: false,
    };
  if (command === "ai_conversation_ack") return;
  if (command === "ai_conversation_delete") {
    snapshots.delete(key(scope, conversation));
    return;
  }
  if (command === "ai_conversations_abort") {
    for (const [id, snapshot] of snapshots)
      if (id.startsWith(`${scope}/`)) {
        snapshot.taskActive = false;
        snapshot.questionBusy = false;
        snapshot.phase = "interrupted";
        for (const run of snapshot.record.runtime?.runs ?? [])
          if (run.state === "running") run.state = "interrupted";
        publish(snapshot);
      }
    return;
  }
  if (command === "ai_conversation_subscribe") {
    const value = ensure(scope, conversation);
    const channels = subscriptions.get(value.generation) ?? [];
    channels.push(args.channel as { onmessage: (value: unknown) => void });
    subscriptions.set(value.generation, channels);
    return copy(value);
  }
  if (command === "ai_conversation_action") {
    const value = ensure(scope, conversation),
      record = value.record,
      action = args.action as ConversationAction;
    if (actions.has(`${value.generation}/${args.actionId}`)) return copy(value);
    actions.add(`${value.generation}/${args.actionId}`);
    if (action.type === "draft") {
      expect(action.expected).toEqual({
        text: record.draft,
        attachments: record.runtime?.draftAttachments ?? [],
        references: record.runtime?.draftReferences ?? [],
      });
      if (action.preserveExpected)
        setDraft(ensure(scope, "preserved").record, action.expected);
      if (action.retain || value.draftTooLarge)
        value.draftTooLarge = action.input.text.length > 65536;
      setDraft(record, action.input);
    }
    if (action.type === "submit") {
      value.draftTooLarge = false;
      record.messages.push({
        role: "user",
        content: action.input.text,
        timestamp: action.timestamp,
      });
      record.runtime!.runs.push({
        id: args.actionId as string,
        state: "running",
        startedAt: action.timestamp,
        usage: [],
        references: action.input.references,
      });
      value.actionId = args.actionId as string;
      value.taskActive = true;
      value.phase = "running";
      if (
        JSON.stringify({
          text: record.draft,
          attachments: record.runtime?.draftAttachments ?? [],
          references: record.runtime?.draftReferences ?? [],
        }) === JSON.stringify(action.input)
      )
        setDraft(record, { text: "", attachments: [], references: [] });
    }
    if (action.type === "enqueue") {
      record.runtime!.pending.push({
        id: args.actionId as string,
        kind: action.kind,
        state: "pending",
        ...action.input,
        timestamp: action.timestamp,
      });
      setDraft(record, { text: "", attachments: [], references: [] });
    }
    if (action.type === "recall") {
      record.draft = record
        .runtime!.pending.map((input) => input.text)
        .concat(record.draft)
        .filter(Boolean)
        .join("\n\n");
      record.runtime!.pending = [];
    }
    if (action.type === "cancel") {
      value.taskActive = false;
      value.phase = "interrupted";
      for (const run of record.runtime!.runs)
        if (run.state === "running") run.state = "interrupted";
    }
    if (action.type === "setDevelopmentMode" && !action.enabled)
      delete record.development;
    if (action.type === "renameTitle") record.title = action.title;
    if (action.type === "retryPersistence") {
      value.phase = "idle";
      value.error = null;
    }
    if (action.type === "presentQuestion")
      record.runtime!.events.push({
        id: action.question.id,
        runId: "questions",
        sequence: record.runtime!.events.length + 1,
        type: "question_presented",
        data: { ...action.question, timestamp: 1 },
      });
    if (action.type === "supersedeQuestion")
      record.runtime!.events.push({
        id: "superseded",
        runId: "questions",
        sequence: record.runtime!.events.length + 1,
        type: "question_superseded",
        data: { questionId: action.questionId },
      });
    publish(value);
    return copy(value);
  }
  throw new Error(`Unexpected command: ${command}`);
}
beforeEach(() => {
  resetIncidents();
  localStorage.clear();
  closeChats([]);
  vi.clearAllMocks();
  snapshots.clear();
  subscriptions.clear();
  actions.clear();
  selection.clear();
  mock.channels.length = 0;
  mock.invoke.mockImplementation(native);
  mock.dictation.mockReturnValue(false);
  Object.assign(workspaceAiSettings("scope", "connection").state, {
    loading: false,
    saving: false,
    error: false,
  });
});
afterEach(() => {
  closeChats([]);
  retainOnboarding([]);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
function actionCalls(type?: string) {
  return mock.invoke.mock.calls.filter(
    ([command, args]) =>
      command === "ai_conversation_action" &&
      (!type || args.action.type === type),
  );
}
async function ready(scope = "scope", conversation = "chat") {
  const chat = workspaceChat(scope, conversation);
  await chat.refresh();
  return chat;
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}
async function started(task: Promise<void>) {
  await flushPromises();
  expect(actionCalls("submit").length).toBeGreaterThan(0);
  return { task };
}

test("a reply stays unread across views and reopening until that reply is seen", async () => {
  vi.stubGlobal("crypto", webcrypto);
  const chat = await ready();
  const list = workspaceConversations("scope");
  async function reply(text: string) {
    chat.state.draft = text;
    const send = chat.send();
    await started(send);
    finish();
    await send;
  }
  await reply("First");
  const first = chat.unreadReply!;
  expect(first).toBeTruthy();
  expect(Object.keys(localStorage)).toContainEqual(
    expect.stringMatching(/^situate\.unread\.v1:[a-f0-9]{64}$/),
  );
  expect(JSON.stringify(localStorage)).not.toContain("scope");
  expect(list.unread("chat")).toBe(true);
  expect(workspaceConversations("other").unread("chat")).toBe(false);
  await reply("Next");
  const next = chat.unreadReply!;
  expect(next).not.toBe(first);
  workspaceChat("scope", "chat").markRead(first);
  expect(list.unread("chat")).toBe(true);
  closeChats([]);
  const restored = workspaceConversations("scope");
  await restored.refresh();
  expect(restored.unread("chat")).toBe(true);
  const reopened = await ready();
  expect(reopened.unreadReply).toBe(next);
  reopened.markRead(next);
  publish(ensure());
  expect(workspaceConversations("scope").unread("chat")).toBe(false);
  closeChats([]);
  expect((await ready()).unreadReply).toBeUndefined();
});

test("a received reply is silent, keeps its own read status and can be seen on either device", async () => {
  const chat = await ready();
  const list = workspaceConversations("scope");
  const remote = ensure();
  const read = new Set(["entry-a-1-9"]);
  mock.invoke.mockImplementation(async (command, args) => {
    if (command === "ai_read_replies")
      return args.entries.filter((id: string) => read.has(id));
    if (command === "ai_mark_reply_read") {
      read.add(args.entry);
      return;
    }
    return native(command, args);
  });
  async function receive(number: number) {
    const id = `run-${number}`;
    remote.record.runtime!.runs.push({
      id,
      state: "running",
      startedAt: 1,
      usage: [],
      references: [],
    });
    remote.actionId = remote.retainedRunId = id;
    remote.replyEntryId = `entry-a-${number}-9`;
    remote.messageEntryIds = [
      ...(remote.messageEntryIds ?? []),
      remote.replyEntryId,
    ];
    finish();
    await flushPromises();
    await list.refresh();
  }
  await receive(1);
  expect(list.unread("chat")).toBe(false);
  await receive(2);
  expect(list.unread("chat")).toBe(true);
  const old = chat.unreadReply!;
  expect(old).toContain("entry-a-2-9");
  read.add("entry-a-2-9");
  await list.refresh();
  expect(chat.unreadReply).toBeUndefined();
  await receive(3);
  chat.markRead(old);
  expect(list.unread("chat")).toBe(true);
  chat.markRead(chat.unreadReply!);
  expect(read.has("entry-a-3-9")).toBe(true);
  expect(list.unread("chat")).toBe(false);
  expect(chatSound).not.toHaveBeenCalled();
  expect(actionCalls()).toHaveLength(0);
  closeChats([]);
  localStorage.clear();
  read.delete("entry-a-3-9");
  const other = workspaceConversations("scope");
  await other.refresh();
  expect(other.unread("chat")).toBe(true);
  expect(chatSound).not.toHaveBeenCalled();
});

test("loading an older reply exposes its exact visibility target without marking it read", async () => {
  finish();
  const snapshot = ensure();
  const message = snapshot.record.messages.pop();
  snapshot.replyEntryId = "older";
  snapshot.messageOffset = 5;
  snapshot.messageEntryIds = ["recent"];
  snapshot.selectedEntryId = snapshot.historyBefore = "recent";
  snapshot.record.messages = [
    { role: "user", content: "Recent", timestamp: 3 },
  ];
  const saved = vi.fn();
  mock.invoke.mockImplementation(async (command, args) => {
    if (command === "ai_read_replies") return [];
    if (command === "ai_mark_reply_read") return saved(args.entry);
    if (command === "ai_conversation_history")
      return {
        metadata: { id: "chat", revision: 1, selectedEntryId: "recent" },
        entries: [
          {
            version: 1,
            id: "older",
            parentId: "previous",
            type: "message",
            data: { message },
          },
        ],
        nextBefore: "older",
        messageOffset: 4,
        eventOffset: 0,
      };
    return native(command, args);
  });
  const chat = await ready();
  const list = workspaceConversations("scope");
  expect(list.unread("chat")).toBe(true);
  expect(chat.unreadReply).toBeUndefined();
  await chat.loadOlder();
  expect(chat.unreadReply).toBe("reply:4:2:entry:older");
  chat.markRead("reply:5:2:entry:older");
  expect(saved).not.toHaveBeenCalled();
  expect(list.unread("chat")).toBe(true);
  chat.markRead(chat.unreadReply!);
  expect(saved).toHaveBeenCalledExactlyOnceWith("older");
  expect(list.unread("chat")).toBe(false);
});

test.each([false, true])("receipt fails, remote read: %s", async (read) => {
  const snapshot = ensure();
  snapshot.replyEntryId = "reply";
  snapshot.messageEntryIds = ["reply"];
  finish();
  const save = deferred<void>();
  let confirmedRead = false;
  const write = vi.fn().mockReturnValueOnce(save.promise);
  mock.invoke.mockImplementation(async (command, args) => {
    if (command === "ai_read_replies") return confirmedRead ? ["reply"] : [];
    if (command === "ai_mark_reply_read") return write(args.entry);
    return native(command, args);
  });
  const chat = await ready();
  const list = workspaceConversations("scope");
  const target = chat.unreadReply!;
  expect(target).toBeTruthy();
  const reobserve = vi.fn();
  const stop = watchEffect(() => reobserve(chat.unreadReply));
  chat.markRead(target);
  chat.markRead(target);
  expect(list.unread("chat")).toBe(false);
  await flushPromises();
  if (read) {
    confirmedRead = true;
    await list.refresh();
  }
  save.reject(new Error("Receipt failed"));
  await flushPromises();
  stop();
  expect(list.unread("chat")).toBe(!read);
  expect(write).toHaveBeenCalledExactlyOnceWith("reply");
  if (!read) {
    expect(reobserve).toHaveBeenCalledExactlyOnceWith(target);
    chat.markRead(target);
    await flushPromises();
    expect(write).toHaveBeenCalledTimes(2);
    expect(list.unread("chat")).toBe(false);
  }
  expect(chat.unreadReply).toBeUndefined();
});

test("a local completion sounds once and a delayed list cannot undo a read", async () => {
  const chat = await ready();
  const list = workspaceConversations("scope");
  const pending = deferred<string[]>();
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_read_replies") return pending.promise;
    if (command === "ai_mark_reply_read") return Promise.resolve();
    return native(command, args);
  });
  chat.state.draft = "Summarize";
  const send = chat.send();
  await started(send);
  const snapshot = ensure();
  snapshot.replyEntryId = "entry-a-1-9";
  snapshot.messageEntryIds = ["input", "entry-a-1-9"];
  finish();
  await send;
  const refresh = list.refresh();
  await flushPromises();
  expect(chatSound).toHaveBeenCalledExactlyOnceWith("reply", chat.state);
  chat.markRead(chat.unreadReply!);
  expect(mock.invoke).toHaveBeenCalledWith("ai_mark_reply_read", {
    scope: "scope",
    conversation: "chat",
    entry: "entry-a-1-9",
  });
  pending.resolve([]);
  await refresh;
  expect(list.unread("chat")).toBe(false);
});

test("deletion removes a stored unread reply", async () => {
  vi.stubGlobal("crypto", webcrypto);
  const chat = await ready();
  chat.state.draft = "Summarize";
  const send = chat.send();
  await started(send);
  finish();
  await send;
  expect(chat.unreadReply).toBeTruthy();
  await chat.deleteConversation();
  closeChats([]);
  const restored = workspaceConversations("scope");
  await restored.refresh();
  expect(restored.unread("chat")).toBe(false);
});

test("only the final live reply sounds, not hydration, queued work or repeated projections", async () => {
  finish();
  const chat = await ready();
  const snapshot = ensure();
  publish(snapshot);
  chat.state.draft = "Summarize";
  const send = chat.send();
  await started(send);
  chat.state.draft = "Include dates";
  await chat.send("followUp");
  finish();
  await send;
  expect(chatSound).not.toHaveBeenCalled();
  expect(chat.unreadReply).toBeUndefined();
  snapshot.record.runtime!.pending = [];
  chat.state.draft = "One more";
  publish(snapshot);
  const last = chat.send();
  await started(last);
  finish();
  await last;
  publish(snapshot);
  await chat.refresh();
  expect(chatSound).toHaveBeenCalledExactlyOnceWith("reply", chat.state);
});

test.each([true, false])(
  "development completion checks activation (activated: %s)",
  async (activated) => {
    const id = crypto.randomUUID();
    const chat = await ready("scope", id);
    chat.state.draft = "Create a schedule";
    const send = chat.send();
    await started(send);
    const snapshot = ensure("scope", id);
    const runId = snapshot.actionId!;
    snapshot.record.development = { version: 2 };
    snapshot.record.runtime!.events.push(
      {
        id: "intent",
        runId,
        sequence: 1,
        type: "tool_intent",
        data: {
          name: "activate_plugin_changes",
          toolCallId: "activate",
          args: {},
        },
      },
      {
        id: "end",
        runId,
        sequence: 2,
        type: "tool_execution_end",
        data: {
          toolCallId: "activate",
          isError: !activated,
          result: { details: { activated }, content: [] },
        },
      },
    );
    publish(snapshot);
    expect(chatSound).not.toHaveBeenCalled();
    finish("scope", id);
    await send;
    expect(chatSound).toHaveBeenCalledExactlyOnceWith(
      activated ? "plugin" : "reply",
      chat.state,
    );
  },
);

test.each(["error", "interrupted"] as const)(
  "terminal %s does not announce a reply",
  async (state) => {
    const chat = await ready();
    chat.state.draft = "Summarize";
    const send = chat.send();
    await started(send);
    const snapshot = ensure();
    snapshot.record.runtime!.runs.at(-1)!.state = state;
    snapshot.phase = "interrupted";
    snapshot.taskActive = false;
    publish(snapshot);
    await send;
    expect(chat.unreadReply).toBeUndefined();
    if (state === "error")
      expect(chatSound).toHaveBeenCalledExactlyOnceWith("error", chat.state);
    else expect(chatSound).not.toHaveBeenCalled();
  },
);

test("a failed question action sounds once per attempt without a new run", async () => {
  const chat = await ready();
  await chat.presentQuestion({
    id: "choose",
    prompt: "Which folder?",
    context: { kind: "fixture" },
  });
  vi.mocked(chatSound).mockClear();
  const snapshot = ensure();
  snapshot.record.runtime!.events.push({
    id: "answered",
    runId: "answer",
    sequence: 2,
    type: "question_answered",
    data: { questionId: "choose", answer: { text: "Notes" } },
  });
  for (const action of ["answer", "retry"]) {
    snapshot.actionId = action;
    snapshot.questionBusy = true;
    publish(snapshot);
    snapshot.error = "native.ai.request.failed";
    snapshot.questionBusy = false;
    publish(snapshot);
    publish(snapshot);
  }
  expect(chatSound).toHaveBeenCalledTimes(2);
  expect(chatSound).toHaveBeenCalledWith("error", chat.state);
  closeChats([]);
  await ready();
  expect(chatSound).toHaveBeenCalledTimes(2);
});

test("a new pending question replaces the ordinary reply cue", async () => {
  const chat = await ready();
  chat.state.draft = "Organize my notes";
  const send = chat.send();
  await started(send);
  const snapshot = ensure();
  snapshot.record.runtime!.events.push({
    id: "ask",
    runId: snapshot.actionId!,
    sequence: 1,
    type: "question_presented",
    data: { id: "choose", prompt: "Which folder?", timestamp: 1 },
  });
  publish(snapshot);
  finish();
  await send;
  expect(chatSound).toHaveBeenCalledExactlyOnceWith("question", chat.state);
  expect(chat.unreadReply).toBe("question:choose");
});

test("deletion stops observing running work and removes only the selected conversation", async () => {
  const chat = await ready();
  await ready("scope", "other");
  const inventory = workspaceConversations("scope");
  await inventory.refresh();
  chat.state.draft = "Read the garden notes";
  const send = chat.send();
  await started(send);
  const late = copy(ensure());
  await chat.deleteConversation();
  await send;
  expect(mock.invoke).toHaveBeenCalledWith("ai_conversation_delete", {
    scope: "scope",
    conversation: "chat",
  });
  expect(inventory.state.conversations.map((item) => item.id)).toEqual([
    "other",
  ]);
  publish(late);
  chat.state.draft = "A late edit";
  const before = actionCalls("draft").length;
  await chat.saveDraft();
  await chat.send();
  expect(actionCalls("draft")).toHaveLength(before);
  await inventory.refresh();
  expect(inventory.state.conversations.map((item) => item.id)).toEqual([
    "other",
  ]);
});
test("deletion is shared across callers and blocks new work while storage is pending", async () => {
  const chat = await ready();
  let complete!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_delete"
      ? new Promise<void>((resolve) => {
          complete = resolve;
        })
      : native(command, args),
  );
  const deletion = chat.deleteConversation();
  expect(workspaceChat("scope", "chat").deleteConversation()).toBe(deletion);
  await flushPromises();
  chat.state.draft = "Do not submit";
  await chat.send();
  expect(actionCalls("submit")).toHaveLength(0);
  expect(
    mock.invoke.mock.calls.filter(
      ([command]) => command === "ai_conversation_delete",
    ),
  ).toHaveLength(1);
  complete();
  await deletion;
});
test("failed deletion retains the conversation, refreshes stopped work and permits retry", async () => {
  const chat = await ready();
  const inventory = workspaceConversations("scope");
  await inventory.refresh();
  const snapshot = ensure();
  snapshot.taskActive = true;
  publish(snapshot);
  expect(chat.state.running).toBe(true);
  mock.invoke.mockImplementationOnce((command) => {
    expect(command).toBe("ai_conversation_delete");
    snapshot.taskActive = false;
    publish(snapshot);
    return Promise.reject(new Error("Storage unavailable"));
  });
  await expect(chat.deleteConversation()).rejects.toThrow(
    "Storage unavailable",
  );
  expect(inventory.state.conversations.map((item) => item.id)).toEqual([
    "chat",
  ]);
  expect(chat.state.running).toBe(false);
  await chat.deleteConversation();
  expect(inventory.state.conversations).toEqual([]);
});
test("failure readback remains part of the shared deletion before another caller can retry", async () => {
  const chat = await ready();
  let complete!: () => void;
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_conversation_delete")
      return Promise.reject(new Error("Storage unavailable"));
    if (command === "ai_conversation_subscribe")
      return new Promise((resolve) => {
        complete = () => {
          void native(command, args).then(resolve);
        };
      });
    return native(command, args);
  });
  const deletion = chat.deleteConversation();
  const failed = expect(deletion).rejects.toThrow("Storage unavailable");
  await flushPromises();
  expect(chat.deleteConversation()).toBe(deletion);
  complete();
  await failed;
  expect(
    mock.invoke.mock.calls.filter(
      ([command]) => command === "ai_conversation_delete",
    ),
  ).toHaveLength(1);
});
test("deleting one matching title during refresh keeps the other chat and ignores the deleted reply", async () => {
  const chat = await ready();
  const inventory = workspaceConversations("scope");
  await inventory.refresh();
  const stale = [
    { id: "chat", title: "Chat", revision: 1, replyEntryId: "deleted-reply" },
    { id: "other", title: "Chat", revision: 1 },
  ];
  const pending = deferred<unknown[]>();
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_conversations") return pending.promise;
    if (command === "ai_read_replies") return Promise.resolve([]);
    return native(command, args);
  });
  const refresh = inventory.refresh();
  await chat.deleteConversation();
  pending.resolve(stale);
  await refresh;
  expect(inventory.state.conversations).toEqual([stale[1]]);
  expect(inventory.unread("chat")).toBe(false);
});

test("archiving survives an in-flight listing and later conversation updates", async () => {
  const chat = await ready();
  const inventory = workspaceConversations("scope");
  await inventory.refresh();
  const stale = copy(inventory.state.conversations);
  let finishStale!: (list: unknown) => void;
  mock.invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishStale = resolve;
      }),
  );
  const refresh = inventory.refresh();
  mock.invoke
    .mockImplementationOnce(async (command, args) => {
      expect(command).toBe("ai_conversation_archive");
      expect(args).toEqual({
        scope: "scope",
        conversation: "chat",
        archived: true,
      });
    })
    .mockResolvedValueOnce([
      { id: "chat", title: "Chat", revision: 0, archived: true },
    ]);

  await inventory.setArchived("chat", true);
  finishStale(stale);
  await refresh;
  expect(inventory.state.conversations[0]?.archived).toBe(true);
  await chat.renameTitle("Garden");
  expect(inventory.state.conversations[0]).toMatchObject({
    title: "Garden",
    archived: true,
  });
});

test.each([
  { targets: [true, false], writes: [true, false], final: false },
  { targets: [true, false, true], writes: [true], final: true },
])(
  "shows each target immediately and serializes only the necessary writes: $targets",
  async ({ targets, writes, final }) => {
    ensure();
    const inventory = workspaceConversations("scope");
    const firstWrite = deferred<void>();
    const lastWrite = deferred<void>();
    let stored = false;
    const started: boolean[] = [];
    mock.invoke.mockImplementation(async (command, args) => {
      if (command === "ai_conversation_archive") {
        started.push(args.archived);
        await (started.length === 1 ? firstWrite.promise : lastWrite.promise);
        stored = args.archived;
        return;
      }
      if (command === "ai_conversations")
        return args.archived === stored
          ? [{ id: "chat", title: "Chat", revision: 0, archived: stored }]
          : [];
      return native(command, args);
    });
    await inventory.refresh();
    const changes = targets.map((target) => {
      const change = inventory.setArchived("chat", target);
      expect(inventory.visibleConversations[0]?.archived).toBe(target);
      return change;
    });
    await inventory.refresh();
    expect(inventory.visibleConversations[0]?.archived).toBe(final);
    expect(stored).toBe(false);
    expect(started).toEqual([true]);

    stored = true;
    await inventory.refresh();
    expect(inventory.visibleConversations[0]?.archived).toBe(final);
    await inventory.setArchiveOpen(true);
    expect(inventory.visibleConversations).toEqual([
      expect.objectContaining({ id: "chat", archived: final }),
    ]);

    const closing = vi.fn();
    const flush = saveChatDrafts("scope").then(closing);
    firstWrite.resolve();
    await flushPromises();
    expect(started).toEqual(writes);
    expect(inventory.visibleConversations[0]?.archived).toBe(final);
    if (!final) {
      expect(stored).toBe(true);
      expect(closing).not.toHaveBeenCalled();
    }
    lastWrite.resolve();
    expect(await Promise.all(changes)).toEqual(
      targets.map((_, i) => i === targets.length - 1),
    );
    await flush;
    await inventory.refresh();
    expect(stored).toBe(final);
    expect(inventory.visibleConversations[0]?.archived).toBe(final);
  },
);

test.each([false, true])(
  "reconciles an unconfirmed archive before deciding whether to restore (on disk: %s)",
  async (stored) => {
    ensure();
    const inventory = workspaceConversations("scope");
    await inventory.refresh();
    const firstWrite = deferred<void>();
    const calls = vi.fn();
    mock.invoke.mockImplementation(async (command, args) => {
      if (command === "ai_conversation_archive") {
        calls(args.archived);
        if (args.archived) return firstWrite.promise;
        stored = false;
        return;
      }
      if (command === "ai_conversations")
        return [{ id: "chat", title: "Chat", revision: 0, archived: stored }];
      return native(command, args);
    });
    const didCommit = stored;
    const archive = inventory.setArchived("chat", true);
    const restore = inventory.setArchived("chat", false);
    firstWrite.reject("Archive write not confirmed");
    expect(await archive).toBe(false);
    expect(await restore).toBe(didCommit);
    expect(calls.mock.calls.flat()).toEqual(didCommit ? [true, false] : [true]);
    expect(stored).toBe(false);
    expect(inventory.visibleConversations[0]?.archived).toBe(false);
    expect(inventory.archiveRetries.size).toBe(0);
  },
);

test("retains the archive target when readback fails and retries it on request", async () => {
  ensure();
  const inventory = workspaceConversations("scope");
  await inventory.refresh();
  mock.invoke
    .mockRejectedValueOnce("Write not confirmed")
    .mockRejectedValueOnce("Read failed");
  await expect(inventory.setArchived("chat", true)).rejects.toBe(
    "Write not confirmed",
  );
  expect(inventory.visibleConversations[0]?.archived).not.toBe(true);
  expect(inventory.archiveRetries.get("chat")).toBe(true);
  mock.invoke.mockResolvedValueOnce(undefined);
  await expect(inventory.setArchived("chat", true)).resolves.toBe(true);
  expect(inventory.visibleConversations[0]?.archived).toBe(true);
  expect(inventory.archiveRetries.size).toBe(0);
});

test("matching readback does not announce a failed write as durable", async () => {
  ensure();
  const inventory = workspaceConversations("scope");
  await inventory.refresh();
  mock.invoke
    .mockRejectedValueOnce("Directory sync failed")
    .mockResolvedValueOnce([
      { id: "chat", title: "Chat", revision: 0, archived: true },
    ]);
  await expect(inventory.setArchived("chat", true)).rejects.toBe(
    "Directory sync failed",
  );
  expect(inventory.visibleConversations[0]?.archived).toBe(true);
  expect(inventory.archiveRetries.get("chat")).toBe(true);
  mock.invoke.mockResolvedValueOnce(undefined);
  await expect(inventory.setArchived("chat", true)).resolves.toBe(true);
  expect(inventory.archiveRetries.size).toBe(0);
});

test("refresh keeps the number of open pages even if a conversation was removed", async () => {
  const inventory = workspaceConversations("scope");
  const rows = Array.from({ length: 31 }, (_, index) => ({
    id: `chat-${index}`,
    title: `Title ${index}`,
    revision: 1,
  }));
  const added = { id: "added", title: "A new chat", revision: 1 };
  mock.invoke.mockResolvedValueOnce(rows).mockResolvedValueOnce(rows.slice(30));
  await inventory.refresh();
  await inventory.loadMore(false);
  expect(inventory.state.conversations).toHaveLength(31);

  const refreshed = [added, ...rows.slice(1)];
  mock.invoke
    .mockResolvedValueOnce(refreshed)
    .mockResolvedValueOnce(refreshed.slice(30));
  await inventory.refresh();
  expect(inventory.state.conversations.map(({ id }) => id)).toEqual(
    expect.arrayContaining(["added", "chat-30"]),
  );
  expect(inventory.state.conversations.some(({ id }) => id === "chat-0")).toBe(
    false,
  );
  expect(inventory.state.hasMore).toBe(false);
});

test("an archive response from before closing cannot replace the reopened archive", async () => {
  const inventory = workspaceConversations("scope");
  let finishClosed!: (value: unknown) => void;
  mock.invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishClosed = resolve;
      }),
  );
  const firstOpen = inventory.setArchiveOpen(true);
  await inventory.setArchiveOpen(false);
  mock.invoke.mockResolvedValueOnce([
    { id: "current", title: "Current archive", revision: 1, archived: true },
  ]);
  await inventory.setArchiveOpen(true);
  finishClosed([
    { id: "old", title: "Old archive", revision: 1, archived: true },
  ]);
  await firstOpen;
  expect(inventory.state.conversations.map(({ id }) => id)).toEqual([
    "current",
  ]);
});

test("listing conversations does not read AI access or attach chat owners", async () => {
  ensure();
  const list = workspaceConversations("scope");
  await list.refresh();
  expect(list.state.conversations.map((item) => item.id)).toEqual(["chat"]);
  expect(mock.invoke.mock.calls.map(([command]) => command)).toEqual([
    "ai_conversations",
  ]);
  expect(recoveryState.page).toBeNull();
});

test("the first local chat survives a pending conversation list refresh", async () => {
  const list = workspaceConversations("scope");
  const pending = deferred<unknown[]>();
  mock.invoke.mockReturnValueOnce(pending.promise);
  const refresh = list.refresh();
  expect(list.state.loading).toBe(true);
  const id = await list.create();
  pending.resolve([]);
  await refresh;
  expect(id).toEqual(expect.any(String));
  expect(list.isLocalDraft(id!)).toBe(true);
  expect(list.state.conversations).toEqual([]);
});

test.each([false, true])(
  "a first send during initial listing keeps earlier conversations (creation rejected: %s)",
  async (rejected) => {
    const title = "Review the garden plan";
    ensure().record.title = title;
    const list = workspaceConversations("scope");
    const id = (await list.create())!;
    const chat = workspaceChat("scope", id);
    chat.state.draft = title;
    const pending = deferred<unknown[]>();
    mock.invoke.mockImplementation((command, args) => {
      if (command === "ai_conversations") return pending.promise;
      if (rejected && command === "ai_create_conversation")
        return Promise.reject(new Error("Storage unavailable"));
      return native(command, args);
    });
    const refresh = list.refresh();
    const send = chat.send();
    if (rejected) {
      await send;
      expect(chat.state.unsaved).toBe(true);
    } else {
      await started(send);
      expect(list.visibleConversations).toMatchObject([{ id, title }]);
      finish("scope", id);
      await send;
    }
    pending.resolve([{ id: "chat", title, revision: 0 }]);
    await refresh;
    expect(list.visibleConversations.map((item) => item.id)).toEqual(
      rejected ? ["chat"] : [id, "chat"],
    );
    expect(list.state.loaded).toBe(true);
  },
);

test("parallel identical prompts keep their own responses and late title updates", async () => {
  const list = workspaceConversations("scope");
  const first = (await list.create())!;
  const second = (await list.create())!;
  const a = workspaceChat("scope", first);
  const b = workspaceChat("scope", second);
  a.state.draft = b.state.draft = "Review the garden plan";
  const sends = Promise.all([a.send(), b.send()]);
  await flushPromises();
  expect(actionCalls("submit")).toHaveLength(2);
  expect(list.visibleConversations.map((item) => item.title)).toEqual([
    "Review the garden plan",
    "Review the garden plan",
  ]);
  const update = ensure("scope", second);
  update.record.title = "Planting calendar";
  publish(update);
  finish("scope", second, "Second reply");
  finish("scope", first, "First reply");
  await sends;
  await list.refresh();
  expect(list.visibleConversations).toEqual(
    expect.arrayContaining([
      expect.objectContaining({ id: first, title: "Review the garden plan" }),
      expect.objectContaining({ id: second, title: "Planting calendar" }),
    ]),
  );
  expect(a.state.messages.at(-1)?.text).toBe("First reply");
  expect(b.state.messages.at(-1)?.text).toBe("Second reply");
});

test("list failures open general recovery, retain known conversations and allow a new chat", async () => {
  ensure();
  const list = workspaceConversations("scope");
  await list.refresh();
  mock.invoke.mockRejectedValueOnce("native.ai.storage.failed");
  await list.refresh();
  expect(recoveryState.page).toBe("unexpected");
  expect(recoveryState.active).toMatchObject({
    boundary: "conversation",
    scope: "scope",
    code: "native.ai.storage.failed",
  });
  expect(list.state.conversations.map((item) => item.id)).toEqual(["chat"]);
  expect(list.state.loading).toBe(false);
  expect(await list.create()).toEqual(expect.any(String));
  expect(list.state.error).toBe("native.ai.storage.failed");
  await list.refresh();
  expect(list.state.error).toBeNull();
});

test("a failed list request from a closed workspace does not open recovery", async () => {
  let reject!: (error: unknown) => void;
  mock.invoke.mockImplementationOnce(
    () =>
      new Promise((_resolve, fail) => {
        reject = fail;
      }),
  );
  const refresh = workspaceConversations("scope").refresh();
  closeChats([]);
  reject("native.ai.storage.failed");
  await refresh;
  expect(recoveryState.incidents).toEqual([]);
});

test("a superseded list failure does not replace a successful refresh", async () => {
  ensure();
  let reject!: (error: unknown) => void;
  mock.invoke.mockImplementationOnce(
    () =>
      new Promise((_resolve, fail) => {
        reject = fail;
      }),
  );
  const list = workspaceConversations("scope");
  const first = list.refresh();
  await list.refresh();
  reject("native.ai.storage.failed");
  await first;
  expect(list.state.conversations.map((item) => item.id)).toEqual(["chat"]);
  expect(recoveryState.incidents).toEqual([]);
});

test("send submits a captured action and renders native partial/final projections without frontend leases or saves", async () => {
  const chat = await ready();
  chat.state.draft = "Read my notes";
  const send = chat.send();
  expect(chat.state.running).toBe(true);
  await started(send);
  const snapshot = ensure();
  snapshot.partialMessage = {
    role: "assistant",
    timestamp: 2,
    content: [{ type: "text", text: "Reading" }],
    stopReason: "pending",
    usage: {
      input: null,
      output: null,
      cacheRead: null,
      cacheWrite: null,
      totalTokens: null,
      cost: {
        input: null,
        output: null,
        cacheRead: null,
        cacheWrite: null,
        total: null,
      },
    },
  };
  publish(snapshot);
  expect(chat.state.messages.at(-1)?.text).toBe("Reading");
  expect(chat.state.draft).toBe("");
  snapshot.partialMessage = null;
  finish();
  await send;
  expect(chat.state.transcript).toHaveLength(2);
  expect(chat.state.messages.at(-1)?.text).toBe("Finished");
  expect(chat.state.running).toBe(false);
  expect(
    mock.invoke.mock.calls.some(([command]) =>
      ["ai_begin", "ai_end", "ai_request", "ai_save_history"].includes(command),
    ),
  ).toBe(false);
});
test("native partial text coexists with retained assistant text across tool activity and completion", async () => {
  const chat = await ready();
  chat.state.draft = "Prepare a reading plan";
  const send = chat.send();
  await started(send);
  const snapshot = ensure();
  const retained: AssistantMessage = {
    role: "assistant",
    timestamp: 2,
    content: [
      {
        type: "text",
        text: "I will check the notes.",
        textSignature: JSON.stringify({
          v: 1,
          id: "intro",
          phase: "commentary",
        }),
      },
      {
        type: "toolCall",
        id: "read",
        name: "read",
        arguments: { path: "Reading.md" },
      },
    ],
    stopReason: "toolUse",
    usage: {
      input: null,
      output: null,
      cacheRead: null,
      cacheWrite: null,
      totalTokens: null,
      cost: {
        input: null,
        output: null,
        cacheRead: null,
        cacheWrite: null,
        total: null,
      },
    },
  };
  snapshot.record.messages.push(retained, {
    role: "toolResult",
    toolCallId: "read",
    toolName: "read",
    content: [],
    isError: false,
    timestamp: 3,
  });
  snapshot.partialMessage = {
    ...retained,
    content: [{ type: "text", text: "Two short sessions" }],
    stopReason: "pending",
    timestamp: 4,
  };
  publish(snapshot);
  expect(
    chat.state.messages
      .filter((message) => message.role === "assistant")
      .map((message) => message.text),
  ).toEqual(["I will check the notes.", "Two short sessions"]);
  expect(snapshot.record.messages[1]).toEqual(retained);
  snapshot.partialMessage = null;
  finish("scope", "chat", "Two short sessions would fit.");
  await send;
  expect(
    chat.state.messages
      .filter((message) => message.role === "assistant")
      .map((message) => message.text),
  ).toEqual(["I will check the notes.", "Two short sessions would fit."]);
  expect(actionCalls("submit")).toHaveLength(1);
  expect(
    mock.invoke.mock.calls.some(([command]) =>
      [
        "ai_request",
        "execute_ai_request",
        "ai_begin",
        "ai_save_history",
      ].includes(command),
    ),
  ).toBe(false);
});
test("reopening attaches to the actual running native owner without inferring interruption or resubmitting", async () => {
  const value = ensure();
  value.taskActive = true;
  value.phase = "running";
  value.record.runtime!.runs.push({
    id: "run",
    state: "running",
    startedAt: 1,
    usage: [],
  });
  const chat = await ready();
  expect(chat.state.running).toBe(true);
  expect(ensure().record.runtime!.runs[0].state).toBe("running");
  expect(actionCalls()).toEqual([]);
  closeChats([]);
  const reopened = await ready();
  expect(reopened.state.running).toBe(true);
  expect(actionCalls()).toEqual([]);
});
test("new typing during submission acknowledgement survives the accepted input's draft clearing", async () => {
  const chat = await ready();
  chat.state.draft = "Original";
  let accept!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.type === "submit"
      ? new Promise((resolve) => {
          accept = () => {
            void native(command, args).then(resolve);
          };
        })
      : native(command, args),
  );
  const send = chat.send();
  await flushPromises();
  chat.state.draft = "New typing";
  accept();
  await flushPromises();
  expect(chat.state.draft).toBe("New typing");
  finish();
  await send;
  await chat.saveDraft();
  expect(ensure().record.draft).toBe("New typing");
});
test("a delayed initial attachment never replaces a locally entered draft", async () => {
  ensure().record.draft = "Stored";
  let attach!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_subscribe"
      ? new Promise((resolve) => {
          attach = () => {
            void native(command, args).then(resolve);
          };
        })
      : native(command, args),
  );
  const chat = workspaceChat("scope", "chat"),
    load = chat.refresh();
  chat.state.draft = "Entered now";
  attach();
  await load;
  expect(chat.state.draft).toBe("Entered now");
  await chat.saveDraft();
  expect(ensure().record.draft).toBe("Entered now");
});
test("an edit before a synchronized submission survives closing and reopening", async () => {
  vi.useFakeTimers();
  const shared = ensure();
  shared.record.draft = "Shared";
  shared.draftStored = true;
  const chat = await ready();
  chat.state.draft = "Still editing";
  const submitted = ensure();
  submitted.record.messages.push({
    role: "user",
    content: "Shared",
    timestamp: 1,
  });
  submitted.record.draft = "";
  submitted.draftStored = false;
  publish(submitted);
  await vi.advanceTimersByTimeAsync(301);
  await saveChatDrafts("scope");
  closeChats([]);
  expect(actionCalls("draft")).toHaveLength(1);
  expect(actionCalls("draft")[0][1].action.retain).toBe(true);
  const reopened = await ready();
  expect(reopened.state.draft).toBe("Still editing");
  expect(actionCalls("submit")).toHaveLength(0);
});

test("an incoming draft before autosave preserves both independent edits", async () => {
  vi.useFakeTimers();
  ensure().record.draft = "Shared";
  const chat = await ready();
  chat.state.draft = "Local edit";
  const remote = ensure();
  remote.record.draft = "Remote edit";
  publish(remote);
  await vi.advanceTimersByTimeAsync(301);
  await saveChatDrafts("scope");
  expect(chat.state.draft).toBe("Local edit");
  expect(
    [...snapshots.values()].map((item) => item.record.draft).sort(),
  ).toEqual(["Local edit", "Remote edit"]);
  expect(actionCalls("submit")).toHaveLength(0);
});

test("a failed draft copy cannot overwrite the incoming input", async () => {
  ensure().record.draft = "Shared";
  const chat = await ready();
  chat.state.draft = "Local edit";
  const remote = ensure();
  remote.record.draft = "Remote edit";
  publish(remote);
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.preserveExpected
      ? Promise.reject("storage unavailable")
      : native(command, args),
  );
  await expect(chat.saveDraft()).rejects.toBe("storage unavailable");
  expect(actionCalls("draft")).toHaveLength(1);
  expect(remote.record.draft).toBe("Remote edit");
  expect(chat.state.draft).toBe("Local edit");
  mock.invoke.mockImplementation(native);
  await chat.retrySave();
  const ids = actionCalls("draft").map(([, args]) => args.actionId);
  expect(ids).toHaveLength(2);
  expect(ids[0]).toBe(ids[1]);
  expect(
    [...snapshots.values()].map((item) => item.record.draft).sort(),
  ).toEqual(["Local edit", "Remote edit"]);
});

test("reverting to the original draft while saving a conflict keeps the latest edit", async () => {
  ensure().record.draft = "Shared";
  const chat = await ready();
  chat.state.draft = "First edit";
  const remote = ensure();
  remote.record.draft = "Remote edit";
  publish(remote);
  let accept!: () => void;
  mock.invoke.mockImplementationOnce(
    (command, args) =>
      new Promise((resolve) => {
        accept = () => {
          void native(command, args).then(resolve);
        };
      }),
  );
  const save = chat.saveDraft();
  await flushPromises();
  chat.state.draft = "Shared";
  accept();
  await save;
  expect(chat.state.draft).toBe("Shared");
  expect(ensure().record.draft).toBe("Shared");
  expect(ensure("scope", "preserved").record.draft).toBe("Remote edit");
});

test("retrying a draft write does not preserve the pending local edit as a conflict", async () => {
  ensure().record.draft = "Shared";
  const chat = await ready();
  chat.state.draft = "First edit";
  let fail!: () => void;
  mock.invoke.mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        fail = () => reject("storage unavailable");
      }),
  );
  const save = chat.saveDraft();
  await flushPromises();
  chat.state.draft = "Latest edit";
  fail();
  await expect(save).rejects.toBe("storage unavailable");
  await chat.retrySave();
  const writes = actionCalls("draft");
  expect(writes).toHaveLength(3);
  expect(writes[1][1].actionId).toBe(writes[0][1].actionId);
  expect(writes[2][1].action.preserveExpected).toBeUndefined();
  expect(snapshots.size).toBe(1);
  expect(ensure().record.draft).toBe("Latest edit");
});

test("typing during a draft action is saved against the newly acknowledged draft, not a stale record", async () => {
  const chat = await ready();
  chat.state.draft = "First";
  let accept!: () => void;
  let delayed = false;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" &&
    args.action.type === "draft" &&
    !delayed
      ? ((delayed = true),
        new Promise((resolve) => {
          accept = () => {
            void native(command, args).then(resolve);
          };
        }))
      : native(command, args),
  );
  const save = chat.saveDraft();
  await flushPromises();
  chat.state.draft = "Second";
  accept();
  await save;
  expect(actionCalls("draft")).toHaveLength(2);
  expect(snapshots.size).toBe(1);
  expect(ensure().record.draft).toBe("Second");
  expect(chat.state.draft).toBe("Second");
});
test("draft persistence belongs to the retained conversation rather than the mounting view", async () => {
  vi.useFakeTimers();
  const first = await ready();
  first.state.draft = "Retained";
  const second = workspaceChat("scope", "chat");
  expect(second.state).toBe(first.state);
  await vi.advanceTimersByTimeAsync(301);
  expect(ensure().record.draft).toBe("Retained");
});
test.each(["steering", "followUp"] as const)(
  "running input is accepted through native %s queue actions",
  async (kind) => {
    const chat = await ready();
    chat.state.draft = "First";
    const send = chat.send();
    await started(send);
    chat.state.draft = "Next";
    await chat.send(kind);
    expect(actionCalls("enqueue")[0][1].action).toMatchObject({
      version: 1,
      type: "enqueue",
      kind,
      input: { text: "Next", attachments: [], references: [] },
    });
    expect(chat.state.pending[0]?.text).toBe("Next");
    expect(chat.state.draft).toBe("");
    finish();
    await send;
    await chat.recallPending();
    expect(chat.state.draft).toBe("Next");
    expect(chat.state.pending).toEqual([]);
  },
);
test("stop is a native action and completion waits for native drain", async () => {
  const chat = await ready();
  chat.state.draft = "Run";
  const send = chat.send();
  await started(send);
  let finishCancel!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.type === "cancel"
      ? new Promise((resolve) => {
          finishCancel = () => {
            void native(command, args).then(resolve);
          };
        })
      : native(command, args),
  );
  let closed = false;
  const closing = chat.abortAndWait().then(() => {
    closed = true;
  });
  await flushPromises();
  expect(closed).toBe(false);
  expect(chat.state.running).toBe(true);
  expect(actionCalls("cancel")[0][1].action.runId).toBe(
    actionCalls("submit")[0][1].actionId,
  );
  finishCancel();
  await closing;
  await send;
  expect(chat.state.running).toBe(false);
});
test("stop before the submission reply uses the known action identity", async () => {
  const chat = await ready();
  chat.state.draft = "Run";
  let accept!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.type === "submit"
      ? new Promise((resolve) => {
          accept = () => {
            void native(command, args).then(resolve);
          };
        })
      : native(command, args),
  );
  const send = chat.send();
  await flushPromises();
  chat.abort();
  await flushPromises();
  expect(actionCalls("cancel")[0][1].action.runId).toBe(
    actionCalls("submit")[0][1].actionId,
  );
  accept();
  await flushPromises();
  finish();
  await send;
});
test("native plugin results complete a submitted turn without another frontend action", async () => {
  const chat = await ready();
  chat.state.draft = "Send the invitation";
  const send = chat.send();
  await started(send);
  const snapshot = ensure();
  snapshot.record.messages.push({
    role: "toolResult",
    toolCallId: "send-invitation",
    toolName: "plugin_demo_send",
    content: [{ type: "text", text: "Invitation sent" }],
    details: { status: 202 },
    isError: false,
    timestamp: 1,
  });
  publish(snapshot);
  expect(chat.state.transcript.at(-1)).toMatchObject({
    toolName: "plugin_demo_send",
    details: { status: 202 },
  });
  finish("scope", "chat", "Invitation sent");
  await send;
  expect(chat.state.running).toBe(false);
  expect(chat.state.messages.at(-1)?.text).toBe("Invitation sent");
  expect(actionCalls().map(([, args]) => args.action.type)).toEqual([
    "draft",
    "submit",
  ]);
});
test("a failed native draft save blocks close even when the editor matches memory", async () => {
  const chat = await ready();
  const snapshot = ensure();
  snapshot.record.draft = "Local edit";
  snapshot.phase = "persistenceFailed";
  snapshot.error = "native.ai.conversation.saveFailed";
  publish(snapshot);
  expect(chat.state.draft).toBe("Local edit");
  await expect(saveChatDrafts("scope")).rejects.toThrow(
    "ai.saveTheConversationBeforeClosing",
  );
  await chat.retrySave();
  expect(actionCalls("retryPersistence")).toHaveLength(1);
  await expect(saveChatDrafts("scope")).resolves.toBeUndefined();
  expect(chat.state.draft).toBe("Local edit");
});

test("native persistence failures retain observed results and retry only persistence", async () => {
  const chat = await ready();
  const snapshot = ensure();
  snapshot.phase = "persistenceFailed";
  snapshot.error = "native.ai.conversation.saveFailed";
  snapshot.record.messages.push({
    role: "toolResult",
    toolCallId: "write",
    toolName: "write",
    content: [{ type: "text", text: "Saved" }],
    details: { revision: "verified" },
    isError: false,
    timestamp: 1,
  });
  publish(snapshot);
  expect(chat.state.unsaved).toBe(true);
  expect(chat.state.transcript[0]).toMatchObject({
    details: { revision: "verified" },
  });
  chat.state.draft = "Next";
  await chat.send();
  expect(actionCalls("submit")).toEqual([]);
  await chat.retrySave();
  expect(actionCalls("retryPersistence")).toHaveLength(1);
  expect(chat.state.unsaved).toBe(false);
  expect(ensure().record.draft).toBe("Next");
});
test("an uncertain action is never automatically resent and explicit retry uses its original identity", async () => {
  const chat = await ready();
  chat.state.draft = "Run";
  let lost = false;
  mock.invoke.mockImplementation(async (command, args) => {
    const result = await native(command, args);
    if (
      command === "ai_conversation_action" &&
      args.action.type === "submit" &&
      !lost
    ) {
      lost = true;
      throw new Error("lost acknowledgement");
    }
    return result;
  });
  await chat.send();
  await flushPromises();
  expect(chat.state.unsaved).toBe(true);
  expect(actionCalls("submit")).toHaveLength(1);
  expect(chat.state.outgoing).toBeUndefined();
  expect(chat.state.messages).toEqual([{ role: "user", text: "Run" }]);
  expect(chat.state.draft).toBe("");
  finish();
  await chat.retrySave();
  const submits = actionCalls("submit");
  expect(submits).toHaveLength(2);
  expect(submits[1][1].actionId).toBe(submits[0][1].actionId);
  expect(
    ensure().record.messages.filter((message) => message.role === "user"),
  ).toHaveLength(1);
});
test("a submission of unknown outcome stays visible until explicit retry confirms it", async () => {
  const chat = await ready();
  chat.state.draft = "Keep this request";
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.type === "submit"
      ? Promise.reject(new Error("delivery unknown"))
      : native(command, args),
  );
  await chat.send();
  expect(chat.state.unsaved).toBe(true);
  expect(chat.state.outgoing?.message.content).toBe("Keep this request");
  expect(chat.state.draft).toBe("");
  const firstId = actionCalls("submit")[0][1].actionId;

  mock.invoke.mockImplementation(native);
  chat.state.draft = "Next request";
  await chat.retrySave();

  expect(actionCalls("submit").map(([, args]) => args.actionId)).toEqual([
    firstId,
    firstId,
  ]);
  expect(chat.state.outgoing).toBeUndefined();
  expect(chat.state.messages).toEqual([
    { role: "user", text: "Keep this request" },
  ]);
  expect(chat.state.draft).toBe("Next request");
});

test("independent conversations retain drafts and stopping one cannot stop another", async () => {
  const first = await ready(),
    second = await ready("scope", "other");
  first.state.draft = "First";
  second.state.draft = "Second";
  const a = first.send(),
    b = second.send();
  await flushPromises();
  first.abort();
  await a;
  expect(second.state.running).toBe(true);
  expect(actionCalls("cancel")[0][1].conversation).toBe("chat");
  finish("scope", "other");
  await b;
});
test.each(["saving", "error"] as const)(
  "%s model settings gate submission without consuming the draft",
  async (field) => {
    const chat = await ready();
    workspaceAiSettings("scope", "connection").state[field] = true;
    chat.state.draft = "Keep";
    await chat.send();
    expect(chat.state.draft).toBe("Keep");
    expect(actionCalls("submit")).toEqual([]);
  },
);
test("model changes are device-local commands independent of conversation content", async () => {
  const chat = await ready();
  mock.invoke.mockClear();
  await chat.selectModel("another");
  expect(mock.invoke).toHaveBeenCalledExactlyOnceWith(
    "ai_select_conversation_model",
    {
      scope: "scope",
      conversation: "chat",
      model: "another",
      connectionId: "connection",
    },
  );
  expect(actionCalls()).toEqual([]);
});
test.each(["high", null])(
  "thinking edit %s uses the model and connection shown at selection",
  async (thinking) => {
    const chat = await ready();
    await chat.selectThinking(thinking);
    expect(mock.invoke).toHaveBeenCalledWith(
      "ai_select_conversation_thinking",
      {
        scope: "scope",
        conversation: "chat",
        thinking,
        expected: { connectionId: "connection", model: "chosen" },
      },
    );
  },
);

test("renewal updates access without replacing the subscription to a running reply", async () => {
  const chat = await ready();
  chat.state.draft = "Continue";
  const send = chat.send();
  await started(send);
  mock.invoke.mockClear().mockImplementation((command, args) => {
    if (command === "ai_conversation_subscribe")
      return Promise.reject(
        new Error("Cannot replace the active subscription"),
      );
    if (command === "ai_status")
      return Promise.resolve({ ...status, selectedModel: "renewed" });
    return native(command, args);
  });

  await refreshWorkspaceChats("scope");
  expect(chat.state.status?.selectedModel).toBe("renewed");
  expect(chat.state.running).toBe(true);
  expect(mock.invoke).not.toHaveBeenCalledWith(
    "ai_conversation_subscribe",
    expect.anything(),
  );
  finish();
  await send;
  expect(chat.state.messages.at(-1)?.text).toBe("Finished");
  expect(chat.state.running).toBe(false);
});

test.each([false, true])(
  "catalog recovery reads access once with notification: %s",
  async (notified) => {
    const chat = await ready();
    chat.state.status = {
      ...status,
      catalog: { source: "unknown", models: [] },
    };
    mock.invoke.mockClear().mockImplementation((command, args) =>
      command === "ai_status"
        ? Promise.resolve({
            ...status,
            catalog: { source: "account", models: ["chosen"] },
          })
        : native(command, args),
    );
    const event = notified && refreshWorkspaceChats("scope");
    await chat.reconcileCatalog();
    await event;
    expect(chat.state.status?.catalog?.models).toEqual(["chosen"]);
    expect(
      mock.invoke.mock.calls.filter(([name]) => name === "ai_status"),
    ).toHaveLength(1);
  },
);

test("renewal notifications during model selection reconcile the status once after the response", async () => {
  const chat = await ready();
  const response = deferred<unknown>();
  const pending = {
    ...status,
    available: false,
    reason: "native.ai.request.refreshing",
  };
  mock.invoke
    .mockClear()
    .mockImplementation((command, args) =>
      command === "ai_select_conversation_model"
        ? response.promise
        : native(command, args),
    );
  const saving = chat.selectModel("chosen");
  await refreshWorkspaceChats("scope");
  await refreshWorkspaceChats("scope");
  expect(chat.state.selectingModel).toBe(true);
  expect(
    mock.invoke.mock.calls.filter(([command]) => command === "ai_status"),
  ).toHaveLength(0);
  response.resolve(pending);
  await saving;
  expect(
    mock.invoke.mock.calls.filter(([command]) => command === "ai_status"),
  ).toHaveLength(1);
  expect(chat.state.status).toMatchObject({
    available: true,
    reason: null,
    selectedModel: "chosen",
  });
});

test("a draft thinking override is not saved for a different recommendation", async () => {
  const id = (await workspaceConversations("scope").create())!;
  const chat = await ready("scope", id);
  await chat.selectThinking("high");
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_preview_conversation_status"
      ? Promise.resolve({ ...status, selectedModel: "new-choice" })
      : native(command, args),
  );
  await chat.refresh();
  chat.state.draft = "Keep this draft";
  const send = chat.send();
  await flushPromises();
  expect(actionCalls("submit")).toHaveLength(1);
  finish("scope", id);
  await send;
  expect(
    mock.invoke.mock.calls.filter(
      ([command]) => command === "ai_select_conversation_thinking",
    ),
  ).toHaveLength(0);
});

test("a deferred status read settles an uncertain selection after failed readback", async () => {
  const chat = await ready();
  const response = deferred<unknown>();
  let first = true;
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_select_conversation_model") return response.promise;
    if (command === "ai_status" && first) {
      first = false;
      throw new Error("readback unavailable");
    }
    return native(command, args);
  });
  const saving = chat.selectModel("chosen");
  await refreshWorkspaceChats("scope");
  response.reject(new Error("uncertain"));
  expect(await saving).toBe(false);
  expect(chat.state.selectionUncertain).toBe(false);
  expect(chat.state.status?.selectedModel).toBe("chosen");
});

test("a draft uses the new account's default without saving the previous account's model", async () => {
  const id = (await workspaceConversations("scope").create())!;
  const chat = await ready("scope", id);
  await chat.selectModel("chosen");
  await chat.selectThinking("high");
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_preview_conversation_status")
      return Promise.resolve({
        ...status,
        config: { ...status.config, connectionId: "new" },
        catalog: { source: "account", models: ["other"] },
        selectedModel: "other",
      });
    if (command === "ai_select_conversation_model")
      throw "native.ai.model.savedUnavailable";
    return native(command, args);
  });
  await chat.refresh();
  expect(chat.state.status?.selectedModel).toBe("other");
  chat.state.draft = "For the new account";
  const send = chat.send();
  await flushPromises();
  expect(
    mock.invoke.mock.calls.filter(([command]) =>
      command.startsWith("ai_select_conversation"),
    ),
  ).toHaveLength(0);
  expect(actionCalls("submit")).toHaveLength(1);
  finish("scope", id);
  await send;
  expect(chat.state.unsaved).toBe(false);
});

test("materializing a draft cannot silently transfer its model to another account", async () => {
  const id = (await workspaceConversations("scope").create())!;
  const chat = await ready("scope", id);
  await chat.selectModel("chosen");
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_select_conversation_model")
      throw "native.ai.model.selectionChanged";
    if (command === "ai_status")
      return Promise.resolve({
        ...status,
        config: { ...status.config, connectionId: "new" },
      });
    return native(command, args);
  });
  chat.state.draft = "Not for the other account";
  await chat.send();
  expect(mock.invoke).toHaveBeenCalledWith("ai_select_conversation_model", {
    scope: "scope",
    conversation: id,
    connectionId: "connection",
    model: "chosen",
  });
  expect(actionCalls("submit")).toHaveLength(0);
  expect(chat.state.draft).toBe("Not for the other account");
});

test("stale status refresh cannot overwrite a newer chosen model", async () => {
  const chat = await ready();
  let statusReply!: (value: unknown) => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_status"
      ? new Promise((resolve) => {
          statusReply = resolve;
        })
      : native(command, args),
  );
  const refresh = chat.refresh();
  await flushPromises();
  await chat.selectModel("new-choice");
  statusReply({ ...status, selectedModel: "old" });
  await refresh;
  expect(chat.state.status?.selectedModel).toBe("new-choice");
});
test("dictation blocks direct and queued sends only for the owning conversation", async () => {
  const chat = await ready();
  chat.state.draft = "Keep";
  mock.dictation.mockImplementation((_scope, id) => id === "chat");
  await chat.send();
  expect(actionCalls("submit")).toEqual([]);
  expect(chat.state.draft).toBe("Keep");
});
test("new chats remain temporary until the first submission", async () => {
  const id = await workspaceConversations("scope").create();
  const chat = workspaceChat("scope", id);
  chat.state.draft = "Temporary";
  await chat.saveDraft();
  expect(mock.invoke).not.toHaveBeenCalled();
  expect(discardUnsentChat("scope", id!)).toBe(true);
});
test("switching a temporary chat keeps its draft and does not submit or create it", async () => {
  const id = await workspaceConversations("scope").createDevelopment("sample");
  const chat = workspaceChat("scope", id);
  chat.state.draft = "Keep the draft";
  await chat.setDevelopmentMode(false);
  expect(chat.state.development).toBeUndefined();
  expect(chat.state.ephemeral).toBe(true);
  await chat.setDevelopmentMode(true);
  expect(chat.state.development).toEqual({ version: 2, pluginId: "sample" });
  expect(chat.state.draft).toBe("Keep the draft");
  expect(actionCalls("submit")).toEqual([]);
});

test("a temporary assignment first sent in chat retains its plugin without entering development", async () => {
  const id = await workspaceConversations("scope").createDevelopment("sample");
  const chat = workspaceChat("scope", id);
  await chat.setDevelopmentMode(false);
  chat.state.draft = "What can this plugin do?";
  const send = chat.send();
  await started(send);
  expect(mock.invoke).toHaveBeenCalledWith(
    "ai_create_conversation",
    expect.objectContaining({
      initial: expect.objectContaining({
        development: { version: 2, pluginId: "sample" },
        developmentPaused: true,
      }),
    }),
  );
  expect(chat.state.development).toBeUndefined();
  finish("scope", id);
  await send;
});

test("an oversized retained draft stays editable and prevents a silent close", async () => {
  const chat = await ready();
  const snapshot = ensure();
  snapshot.draftTooLarge = true;
  snapshot.record.draft = "a".repeat(70 * 1024);
  publish(snapshot);
  await expect(saveChatDrafts("scope")).rejects.toThrow(
    "native.ai.conversation.tooLargeToSave",
  );
  expect(chat.state.error).toBe("native.ai.conversation.tooLargeToSave");
  expect(chat.state.draft).toBe(snapshot.record.draft);
  expect(chat.state.unsaved).toBe(false);
  snapshot.draftTooLarge = false;
  snapshot.record.draft = "Short";
  publish(snapshot);
  await expect(saveChatDrafts("scope")).resolves.toBeUndefined();
});

test("a recovered draft can be shortened after creation rejects its size", async () => {
  const chat = await ready();
  chat.state.draft = "a".repeat(70 * 1024);
  snapshots.delete(key("scope", "chat"));
  mock.invoke.mockImplementation(async (command, args) => {
    if (
      command === "ai_create_conversation" &&
      args.initial.draft.length > 65536
    )
      throw "native.ai.conversation.tooLargeToSave";
    return native(command, args);
  });
  const id = await workspaceConversations("scope").recoverMissingDraft(
    "chat",
    () => true,
  );
  const recovered = workspaceChat("scope", id);
  await expect(saveChatDrafts("scope")).rejects.toThrow();
  recovered.state.draft = "Short";
  await recovered.retrySave();
  expect(actionCalls("retryPersistence")).toEqual([]);
  expect(ensure("scope", id).record.draft).toBe("Short");
  expect(ensure("scope", id).record.title).toBe("");
  await expect(saveChatDrafts("scope")).resolves.toBeUndefined();
});

test("an open synchronized draft is not recreated after deletion unless edited", async () => {
  const initial = ensure();
  initial.record.draft = "Already saved";
  initial.draftStored = true;
  const chat = await ready();
  expect(chat.state.draft).toBe("Already saved");
  snapshots.delete(key("scope", "chat"));
  expect(
    await workspaceConversations("scope").recoverMissingDraft(
      "chat",
      () => true,
    ),
  ).toBeUndefined();
  expect(
    mock.invoke.mock.calls.some(([name]) => name === "ai_create_conversation"),
  ).toBe(false);
});

test("input recovered after a remote deletion survives closing and reopening without sending", async () => {
  const initial = ensure();
  initial.record.draft = "Already saved";
  initial.draftStored = true;
  const chat = await ready();
  chat.state.draft = "Notes before deletion";
  snapshots.delete(key("scope", "chat"));
  const id = await workspaceConversations("scope").recoverMissingDraft(
    "chat",
    () => true,
  );
  expect(id).toBeTruthy();
  await saveChatDrafts("scope");
  closeChats([]);
  expect(snapshots.get(key("scope", id!))?.record.draft).toBe(
    "Notes before deletion",
  );
  const reopened = await ready("scope", id);
  expect(reopened.state.draft).toBe("Notes before deletion");
  expect(reopened.state.title).not.toContain("Notes before deletion");
  expect(actionCalls("submit")).toHaveLength(0);
});

test("an older fork can pause existing development but cannot start a new assignment", async () => {
  const id = "a".repeat(64);
  ensure("scope", id).record.development = { version: 2 };
  const chat = await ready("scope", id);
  await chat.setDevelopmentMode(false);
  expect(actionCalls("setDevelopmentMode")).toHaveLength(1);
  expect(chat.state.development).toBeUndefined();
  await expect(chat.setDevelopmentMode(true)).rejects.toThrow(
    "pluginDevelopment.modeUnavailable",
  );
});

test("a running conversation adopts development mode without opening another chat", async () => {
  const id = "00000000-0000-4000-8000-000000000001";
  const chat = await ready("scope", id);
  const inventory = workspaceConversations("scope");
  await inventory.refresh();
  chat.state.draft = "Build a garden plugin";
  const send = chat.send();
  await started(send);
  const snapshot = ensure("scope", id);
  expect(chat.state.development).toBeUndefined();
  snapshot.record.development = { version: 2 };
  publish(snapshot);
  expect(chat.state.development).toEqual({ version: 2 });
  expect(chat.state.running).toBe(true);
  expect(inventory.state.conversations).toMatchObject([
    { id, development: { version: 2 } },
  ]);
  finish("scope", id);
  await send;
  expect(chat.state.development).toEqual({ version: 2 });
});

test.each([undefined, "sample"])(
  "temporary development chats preserve their starting context (%s)",
  async (pluginId) => {
    const id =
      await workspaceConversations("scope").createDevelopment(pluginId);
    const chat = workspaceChat("scope", id);
    chat.state.draft = "Build notes";
    const send = chat.send();
    await flushPromises();
    expect(ensure("scope", id).record.development).toEqual({
      version: 2,
      ...(pluginId ? { pluginId } : {}),
    });
    expect(actionCalls("submit")).toHaveLength(1);
    finish("scope", id);
    await send;
  },
);
test("the first submission retains workspace and external selections without uploading files", async () => {
  const id = await workspaceConversations("scope").create();
  const chat = workspaceChat("scope", id);
  await chat.pickAttachments();
  expect(mock.invoke).toHaveBeenCalledExactlyOnceWith("ai_attachment_pick", {
    scope: "scope",
  });
  expect(chat.state.ephemeral).toBe(true);
  chat.state.draft = "Read";
  const send = chat.send();
  await flushPromises();
  const input = {
    attachments: [
      {
        id: "selected-attachment",
        name: "report.pdf",
        size: 67,
        mimeType: "text/plain",
      },
    ],
    references: [
      {
        kind: "live",
        workspaceId: "scope",
        path: "files/report.xlsx",
        anchorRevision: "a".repeat(40),
      },
    ],
  };
  const creation = mock.invoke.mock.calls.find(
    ([command]) => command === "ai_create_conversation",
  )![1];
  expect(creation.initial).toEqual({ draft: "Read", ...input });
  expect(actionCalls("submit")[0][1].action.input).toEqual({
    text: "Read",
    ...input,
  });
  finish("scope", id);
  await send;
});
test("a native drop adds attachments to the saved draft without sending", async () => {
  const chat = await ready();
  chat.state.draft = "Review";
  await chat.attachDroppedFiles("native-drop");

  expect(mock.invoke).toHaveBeenCalledWith("ai_attachment_drop", {
    scope: "scope",
    dropId: "native-drop",
  });
  expect(ensure().record).toMatchObject({
    draft: "Review",
    runtime: {
      draftAttachments: [{ name: "report.pdf" }],
      draftReferences: [{ path: "files/report.xlsx" }],
    },
  });
  expect(actionCalls("submit")).toHaveLength(0);
});

test("cancelling a shared file picker leaves the saved draft unchanged", async () => {
  const chat = await ready();
  chat.state.draft = "Keep this draft";
  await chat.saveDraft();
  let cancel!: (value: unknown) => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_attachment_pick"
      ? new Promise((resolve) => {
          cancel = resolve;
        })
      : native(command, args),
  );
  mock.invoke.mockClear();
  const selection = chat.pickAttachments();
  expect(chat.pickAttachments()).toBe(selection);
  await flushPromises();
  cancel({ attachments: [], references: [], failed: false });
  await selection;
  expect(mock.invoke).toHaveBeenCalledExactlyOnceWith("ai_attachment_pick", {
    scope: "scope",
  });
  expect(chat.state.draft).toBe("Keep this draft");
  expect(chat.state.attachmentBusy).toBe(false);
});

test("draft recovery includes images queued while the first paste is pending", async () => {
  const chat = await ready();
  const first = deferred<unknown>();
  const second = deferred<unknown>();
  const pending = [first, second];
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_attachment_put") return pending.shift()!.promise;
    if (command === "ai_conversation_action")
      return Promise.reject("native.ai.conversation.notFound");
    return native(command, args);
  });
  const image = (id: string) => ({
    id,
    name: id + ".png",
    mimeType: "image/png",
    size: 4,
  });
  const paste = (id: string) =>
    chat.attachPastedImages([
      new File([new Uint8Array([137, 80, 78, 71])], image(id).name, {
        type: "image/png",
      }),
    ]);
  const one = paste("first");
  await flushPromises();
  snapshots.delete(key("scope", "chat"));
  const recovery = workspaceConversations("scope").recoverMissingDraft(
    "chat",
    () => true,
  );
  const two = paste("second");
  first.resolve(image("first"));
  await one;
  await flushPromises();
  second.resolve(image("second"));
  await two;
  const id = await recovery;
  expect(id).toBeTruthy();
  await saveChatDrafts("scope");
  closeChats([]);
  const reopened = await ready("scope", id);
  expect(reopened.state.draftAttachments).toEqual([
    image("first"),
    image("second"),
  ]);
  expect(actionCalls("submit")).toHaveLength(0);
});

test("an image pasted while the file picker is open joins the saved draft without sending", async () => {
  const chat = await ready();
  chat.state.draft = "Keep this draft";
  await chat.saveDraft();
  let select!: (value: unknown) => void;
  const image = {
    id: "image",
    name: "pasted.png",
    mimeType: "image/png",
    size: 4,
  };
  const report = {
    id: "report",
    name: "report.pdf",
    mimeType: "text/plain",
    size: 19,
  };
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_attachment_pick")
      return new Promise((resolve) => {
        select = resolve;
      });
    if (command === "ai_attachment_put") return Promise.resolve(image);
    return native(command, args);
  });

  const selection = chat.pickAttachments();
  const paste = chat.attachPastedImages([
    new File([new Uint8Array([137, 80, 78, 71])], image.name, {
      type: image.mimeType,
    }),
  ]);
  await flushPromises();
  expect(chat.state.attachmentBusy).toBe(true);
  expect(mock.invoke).not.toHaveBeenCalledWith(
    "ai_attachment_put",
    expect.anything(),
  );
  select({ attachments: [report], references: [], failed: false });
  await Promise.all([selection, paste]);
  expect(ensure().record).toMatchObject({
    draft: "Keep this draft",
    runtime: { draftAttachments: [report, image] },
  });
  expect(chat.state.attachmentBusy).toBe(false);
  expect(actionCalls("submit")).toHaveLength(0);
});

test.each([
  { count: 0, failed: true, error: "chat.attachmentFailed" },
  { count: 33, failed: false, error: "references.tooMany" },
])(
  "saves valid external selections when another attachment fails ($error)",
  async ({ count, failed, error }) => {
    const chat = await ready();
    const attachment = {
      id: "external",
      name: "report.xlsx",
      size: 127,
      mimeType: "text/plain",
    };
    mock.invoke.mockImplementation((command, args) =>
      command === "ai_attachment_pick"
        ? Promise.resolve({
            attachments: [attachment],
            references: Array.from({ length: count }, (_, index) => ({
              kind: "live",
              workspaceId: "scope",
              path: `report-${index}.xlsx`,
              anchorRevision: "a".repeat(40),
            })),
            failed,
          })
        : native(command, args),
    );
    await chat.pickAttachments();
    expect(ensure().record.runtime?.draftAttachments).toEqual([attachment]);
    expect(chat.state.draftReferences).toEqual([]);
    expect(chat.state.error).toBe(error);
    expect(actionCalls("submit")).toHaveLength(0);
  },
);

test.each([
  ["native.workspace.session.inactive", "native.workspace.session.inactive"],
  ["Unexpected picker failure", "chat.attachmentFailed"],
])(
  "reports a rejected picker without losing existing input (%s)",
  async (rejection, error) => {
    const chat = await ready();
    chat.state.draft = "Keep this draft";
    await chat.saveDraft();
    mock.invoke.mockImplementation((command, args) =>
      command === "ai_attachment_pick"
        ? Promise.reject(rejection)
        : native(command, args),
    );
    await chat.pickAttachments();
    expect(chat.state.error).toBe(error);
    expect(chat.state.draft).toBe("Keep this draft");
    expect(chat.state.attachmentBusy).toBe(false);
  },
);

test("the first send waits for access and settings and submits the draft captured at send", async () => {
  const access = deferred<typeof status>();
  const preferences = deferred<unknown>();
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_preview_conversation_status") return access.promise;
    if (command === "ai_settings_load") return preferences.promise;
    return native(command, args);
  });
  const id = (await workspaceConversations("scope").create())!;
  const chat = workspaceChat("scope", id);
  const refresh = chat.refresh();
  chat.state.draft = "Review the notes";
  const send = chat.send();
  chat.state.draft = "A different draft";
  expect(chat.send()).toBe(send);
  await flushPromises();
  expect(actionCalls("submit")).toHaveLength(0);

  const settings = workspaceAiSettings("scope", "connection");
  const loading = settings.refresh();
  access.resolve(status);
  await refresh;
  await flushPromises();
  expect(actionCalls("submit")).toHaveLength(0);

  preferences.resolve({ version: 1, chat: null });
  await loading;
  await flushPromises();
  expect(actionCalls("submit")).toHaveLength(1);
  expect(actionCalls("submit")[0][1].action.input.text).toBe(
    "Review the notes",
  );
  finish("scope", id);
  await send;
  expect(chat.state.draft).toBe("A different draft");
});

test.each(["unavailable", "read failure", "cancelled"])(
  "a first send waiting for access leaves the draft intact when %s",
  async (outcome) => {
    const access = deferred<
      Omit<typeof status, "config"> & { config: typeof status.config | null }
    >();
    mock.invoke.mockImplementation((command, args) =>
      command === "ai_preview_conversation_status"
        ? access.promise
        : native(command, args),
    );
    const id = (await workspaceConversations("scope").create())!;
    const chat = workspaceChat("scope", id);
    const refresh = chat.refresh();
    chat.state.draft = "Review the notes";
    const send = chat.send();
    if (outcome === "cancelled") {
      chat.abort();
      await send;
      expect(chat.state.submitting).toBe(false);
      access.resolve(status);
    } else if (outcome === "read failure") {
      access.reject(new Error("Read failed"));
    } else {
      access.resolve({ ...status, available: false, config: null });
    }
    await refresh;
    await send;
    expect(
      mock.invoke.mock.calls.some(
        ([command]) => command === "ai_create_conversation",
      ),
    ).toBe(false);
    expect(actionCalls("submit")).toHaveLength(0);
    expect(chat.state.draft).toBe("Review the notes");
    if (outcome === "read failure")
      expect(chat.state.error).toBe(
        "ai.aiAccessOrConversationHistoryCouldNotBeRead",
      );
    if (outcome === "unavailable")
      expect(chat.state.error).toEqual(new Error("native.ai.access.required"));
  },
);

test.each([false, true])(
  "first submission accepts an omitted empty runtime (lost creation receipt: %s)",
  async (lostReceipt) => {
    const id = await workspaceConversations("scope").create();
    const chat = workspaceChat("scope", id);
    chat.state.draft = "Keep the original input";
    mock.invoke.mockImplementation(async (command, args) => {
      const value = await native(command, args);
      if (
        command === "ai_create_conversation" ||
        command === "ai_conversation_read"
      )
        delete (value as ConversationRecord).runtime;
      if (command === "ai_create_conversation" && lostReceipt)
        throw new Error("Creation acknowledgement lost");
      return value;
    });
    const send = chat.send();
    await flushPromises();
    expect(actionCalls("submit")).toHaveLength(1);
    expect(actionCalls("submit")[0][1].action.input.text).toBe(
      "Keep the original input",
    );
    expect(chat.state.unsaved).toBe(false);
    expect(
      mock.invoke.mock.calls.filter(
        ([command]) => command === "ai_create_conversation",
      ),
    ).toHaveLength(1);
    if (lostReceipt)
      expect(mock.invoke).toHaveBeenCalledWith("ai_conversation_read", {
        scope: "scope",
        conversation: id,
      });
    finish("scope", id);
    await send;
  },
);

test("stopping a large first message keeps the input until it can be saved", async () => {
  const id = (await workspaceConversations("scope").create())!;
  const chat = workspaceChat("scope", id);
  const text = "x".repeat(70 * 1024);
  chat.state.draft = text;
  mock.invoke.mockImplementation(async (command, args) => {
    if (
      command === "ai_create_conversation" &&
      args.initial.draft.length > 65536
    )
      throw "native.ai.conversation.tooLargeToSave";
    const result = await native(command, args);
    if (command === "ai_create_conversation") chat.abort();
    return result;
  });
  await chat.send();
  expect(actionCalls("submit")).toHaveLength(0);
  expect(chat.state.draft).toBe(text);
  await expect(saveChatDrafts("scope")).rejects.toThrow(
    "native.ai.conversation.tooLargeToSave",
  );
  chat.state.draft = "Short";
  await saveChatDrafts("scope");
  expect(ensure("scope", id).record.draft).toBe("Short");
});

test("a first message can exceed the portable draft size without being truncated or sent twice", async () => {
  const id = (await workspaceConversations("scope").create())!;
  const chat = workspaceChat("scope", id);
  const input = "x".repeat(70 * 1024);
  chat.state.draft = input;
  mock.invoke.mockImplementation(async (command, args) => {
    if (
      command === "ai_create_conversation" &&
      args.initial.draft.length > 65536
    )
      throw "native.ai.conversation.tooLargeToSave";
    return native(command, args);
  });
  const task = chat.send();
  await flushPromises();
  expect(actionCalls("submit")).toHaveLength(1);
  expect(actionCalls("submit")[0][1].action.input.text).toBe(input);
  finish("scope", id);
  await task;
  expect(ensure("scope", id).record.draft).toBe("");
  expect(chat.state.unsaved).toBe(false);
});

test("first submission rejects a creation receipt containing existing execution history", async () => {
  const id = await workspaceConversations("scope").create();
  const chat = workspaceChat("scope", id);
  chat.state.draft = "New request";
  mock.invoke.mockImplementation(async (command, args) => {
    const value = await native(command, args);
    if (command === "ai_create_conversation") {
      (value as ConversationRecord).runtime!.runs.push({
        id: "existing",
        state: "completed",
        startedAt: 1,
      });
    }
    return value;
  });
  await chat.send();
  expect(actionCalls("submit")).toHaveLength(0);
  expect(chat.state.unsaved).toBe(true);
});

test("uncertain conversation creation reads the canonical record without submitting runtime authority", async () => {
  const id = await workspaceConversations("scope").create();
  const chat = workspaceChat("scope", id);
  chat.state.draft = "Keep the original input";
  mock.invoke.mockImplementation(async (command, args) => {
    const value = await native(command, args);
    if (command === "ai_create_conversation")
      throw new Error("Creation acknowledgement lost");
    return value;
  });
  const send = chat.send();
  await flushPromises();
  expect(
    mock.invoke.mock.calls.filter(
      ([command]) => command === "ai_create_conversation",
    ),
  ).toHaveLength(1);
  expect(mock.invoke).toHaveBeenCalledWith("ai_conversation_read", {
    scope: "scope",
    conversation: id,
  });
  expect(actionCalls("submit")).toHaveLength(1);
  finish("scope", id);
  await send;
});
test("a file selection that completes after an unsent chat is discarded never creates or submits", async () => {
  const id = (await workspaceConversations("scope").create())!;
  const chat = workspaceChat("scope", id);
  let reply!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_attachment_pick"
      ? new Promise((resolve) => {
          reply = () =>
            resolve({ attachments: [], references: [], failed: false });
        })
      : native(command, args),
  );
  const selection = chat.pickAttachments();
  await flushPromises();
  expect(discardUnsentChat("scope", id)).toBe(true);
  reply();
  await selection;
  expect(mock.invoke).toHaveBeenCalledExactlyOnceWith("ai_attachment_pick", {
    scope: "scope",
  });
});
test("native tool provenance and measured work periods render without recomputation or execution", async () => {
  const value = ensure();
  value.record.runtime!.events = [
    {
      id: "start",
      runId: "run",
      sequence: 1,
      type: "work_block_start",
      data: { workId: "work", startedAt: 1, startMessageCount: 0 },
    },
    {
      id: "call",
      runId: "run",
      sequence: 2,
      type: "tool_intent",
      data: {
        name: "write",
        args: { path: "note.md" },
        pluginId: "notes",
        pluginName: "Notes",
        messageIndex: 0,
      },
    },
    {
      id: "end",
      runId: "run",
      sequence: 3,
      type: "tool_execution_end",
      data: {
        toolCallId: "call",
        result: {
          content: [{ type: "text", text: "Saved" }],
          details: { change: { path: "note.md" } },
        },
        isError: false,
        durationMs: 15,
      },
    },
    {
      id: "work-end",
      runId: "run",
      sequence: 4,
      type: "work_block_end",
      data: {
        workId: "work",
        startMessageCount: 0,
        messageCount: 0,
        durationMs: 20,
        outcome: "complete",
      },
    },
  ];
  const chat = await ready();
  expect(chat.state.toolActivity[0]).toMatchObject({
    id: "call",
    pluginId: "notes",
    pluginName: "Notes",
    messageIndex: 0,
    state: "completed",
    durationMs: 15,
  });
  expect(chat.state.workBlocks).toEqual([
    {
      id: "work",
      startMessageCount: 0,
      messageCount: 0,
      durationMs: 20,
      outcome: "complete",
    },
  ]);
  expect(actionCalls()).toEqual([]);
});
test.each(["pending", "answered"] as const)(
  "ordinary native input remains usable after guidance ends with a retained %s setup decision",
  async (questionStatus) => {
    const session = onboardingSession("scope");
    session.state.record = {
      ...newOnboardingRecord(),
      step: "sources",
      conversationId: "chat",
      instructionRevision: "a".repeat(40),
    };
    const question = setupQuestion("scope", "chat")!;
    const chat = await ready();
    await chat.presentQuestion(question);
    if (questionStatus === "answered") {
      const snapshot = ensure();
      snapshot.record.runtime!.events.push({
        id: "answered",
        runId: "questions",
        sequence: 2,
        type: "question_answered",
        data: {
          questionId: question.id,
          answer: { text: "Continue", choiceId: "support" },
        },
      });
      publish(snapshot);
      expect(chat.state.questionActionPending).toBe(question.id);
    }
    session.state.record = {
      ...session.state.record!,
      step: "complete",
      entered: true,
    };
    chat.state.draft = "Continue with the remaining source files.";
    const send = chat.send();
    await started(send);
    expect(chat.state.draft).toBe("");
    expect(ensure().record.messages.at(-1)).toMatchObject({
      role: "user",
      content: "Continue with the remaining source files.",
    });
    expect(actionCalls("answerQuestion")).toHaveLength(0);
    expect(actionCalls("retryQuestionAction")).toHaveLength(0);
    finish();
    await send;
  },
);
test("retained questions remain answerable offline through native actions", async () => {
  const chat = await ready();
  await chat.presentQuestion({
    id: "question",
    prompt: "Choose",
    suggestions: [{ id: "yes", label: "Yes" }],
  });
  chat.state.status = { ...status, available: false };
  expect(chat.state.questions[0].status).toBe("pending");
  await chat.answerQuestion({ questionId: "question", choiceId: "yes" });
  expect(actionCalls("answerQuestion")[0][1].action).toMatchObject({
    response: { questionId: "question", choiceId: "yes" },
    input: { text: "", attachments: [], references: [] },
  });
  expect(actionCalls("submit")).toEqual([]);
});
test("invalid and duplicate question answers cannot invoke native actions", async () => {
  const chat = await ready();
  await chat.presentQuestion({ id: "question", prompt: "Choose" });
  expect(() =>
    chat.answerQuestion({ questionId: "question", text: " " }),
  ).toThrow();
  chat.state.questionBusy = true;
  await expect(
    chat.answerQuestion({ questionId: "question", text: "Answer" }),
  ).rejects.toThrow("busy");
  expect(actionCalls("answerQuestion")).toEqual([]);
});
test("superseding and explicit question retries use distinct native actions", async () => {
  const chat = await ready();
  await chat.presentQuestion({ id: "question", prompt: "Choose" });
  await chat.supersedeQuestion("question");
  expect(chat.state.questions[0].status).toBe("superseded");
  await chat.retryQuestionAction("question");
  expect(actionCalls("retryQuestionAction")[0][1].action.questionId).toBe(
    "question",
  );
});
test("renames and plugin notices are field-specific owner actions", async () => {
  const chat = await ready();
  await chat.renameTitle("New title");
  await chat.notifyPluginAvailable(
    { pluginId: "notes", pluginName: "Notes" },
    "run",
  );
  expect(chat.state.title).toBe("New title");
  expect(actionCalls("renameTitle")[0][1].action).toEqual({
    version: 1,
    type: "renameTitle",
    expected: "Chat",
    title: "New title",
  });
  expect(actionCalls("notifyPluginAvailable")[0][1].action).toEqual({
    version: 1,
    type: "notifyPluginAvailable",
    pluginId: "notes",
  });
});
test("workspace close refuses running work and abort waits for all conversations", async () => {
  const a = await ready(),
    b = await ready("scope", "other");
  a.state.draft = "A";
  b.state.draft = "B";
  const first = a.send(),
    second = b.send();
  await flushPromises();
  expect(workspaceChatActivity("scope").running).toBe(true);
  await expect(saveChatDrafts("scope")).rejects.toThrow(
    "saveTheConversationBeforeClosing",
  );
  await abortWorkspaceChats("scope");
  await first;
  await second;
  expect(workspaceChatActivity("scope").running).toBe(false);
});
test("refreshing connection status reaches retained conversations without replacing local drafts", async () => {
  const first = await ready(),
    second = await ready("scope", "other");
  first.state.draft = "First";
  second.state.draft = "Second";
  await refreshWorkspaceChats("scope");
  expect(first.state.draft).toBe("First");
  expect(second.state.draft).toBe("Second");
});
test("refreshing AI access replaces an inventory read that is still in flight", async () => {
  const stale = deferred<[]>();
  mock.invoke
    .mockReturnValueOnce(stale.promise)
    .mockResolvedValueOnce([status]);
  const inventory = workspaceChatConnections("scope");
  const pending = inventory.check();

  await refreshWorkspaceChats("scope");
  expect(inventory.state.result).toBe("present");
  stale.resolve([]);
  await pending;
  expect(inventory.state.result).toBe("present");
});
test("unreadable native history protects local input and never falls back to prototype commands", async () => {
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_subscribe"
      ? Promise.resolve({
          ...ensure(),
          record: { ...ensure().record, version: 1 },
        })
      : native(command, args),
  );
  const chat = workspaceChat("scope", "chat");
  chat.state.draft = "Keep";
  await chat.refresh();
  expect(chat.state.loadError).toBeTruthy();
  await chat.send();
  expect(chat.state.draft).toBe("Keep");
  expect(actionCalls()).toEqual([]);
});
test("identity-bound references stay in draft, queue and run actions without frontend resolution or path rebinding", async () => {
  const chat = await ready();
  const reference = {
    kind: "live" as const,
    workspaceId: "scope",
    path: "Notes.md",
    anchorRevision: "a".repeat(40),
  };
  await chat.addReference(reference);
  expect(ensure().record.runtime?.draftReferences).toEqual([reference]);
  const send = chat.send();
  await flushPromises();
  expect(actionCalls("submit")[0][1].action.input).toMatchObject({
    text: "",
    references: [reference],
  });
  expect(chat.state.runReferences).toEqual([reference]);
  expect(
    mock.invoke.mock.calls.some(
      ([command]) =>
        command === "files_request" || command === "ai_attachment_read",
    ),
  ).toBe(false);
  finish();
  await send;
});
test("cross-workspace and unanchored references cannot be staged or submitted", async () => {
  const chat = await ready();
  await expect(
    chat.addReference({
      kind: "live",
      workspaceId: "other",
      path: "Notes.md",
      anchorRevision: "a".repeat(40),
    }),
  ).rejects.toThrow("invalid");
  await expect(
    chat.addReference({
      kind: "live",
      workspaceId: "scope",
      path: "Notes.md",
      anchorRevision: "",
    }),
  ).rejects.toThrow("invalid");
  expect(chat.state.draftReferences).toEqual([]);
  expect(actionCalls()).toEqual([]);
});
test("a title explicitly chosen before first send reaches the owner before automatic generation can start", async () => {
  const id = await workspaceConversations("scope").create();
  const chat = workspaceChat("scope", id);
  await chat.renameTitle("My title");
  chat.state.draft = "Build a reading inbox";
  const send = chat.send();
  await flushPromises();
  expect(ensure("scope", id).record.title).toBe("My title");
  const calls = mock.invoke.mock.calls.filter(
    ([command]) => command === "ai_conversation_action",
  );
  expect(
    calls.findIndex(([, args]) => args.action.type === "renameTitle"),
  ).toBeLessThan(calls.findIndex(([, args]) => args.action.type === "submit"));
  finish("scope", id);
  await send;
});
test("a deterministic admission rejection remains visible without dropping the captured draft or replaying", async () => {
  const chat = await ready();
  await chat.pickAttachments();
  chat.state.draft = "Keep my input";
  const acknowledgement = deferred<ConversationSnapshot>();
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.type === "submit"
      ? acknowledgement.promise
      : native(command, args),
  );
  const sending = chat.send();
  await flushPromises();
  expect(chat.state.outgoing?.message.content).toBe(
    "Keep my input\nreport.pdf\nfiles/report.xlsx",
  );
  expect(chat.state.draftAttachments).toEqual([]);
  expect(chat.state.draftReferences).toEqual([]);
  chat.state.draft = "New typing";
  acknowledgement.reject("native.ai.conversation.conflict");
  await sending;
  expect(chat.state.outgoing).toBeUndefined();
  expect(chat.state.draft).toBe("Keep my input\n\nNew typing");
  expect(chat.state.draftAttachments).toMatchObject([
    { id: "selected-attachment" },
  ]);
  expect(chat.state.draftReferences).toMatchObject([
    { path: "files/report.xlsx" },
  ]);
  expect(chat.state.error).toBe("native.ai.conversation.conflict");
  expect(chat.state.unsaved).toBe(false);
  expect(actionCalls("submit")).toHaveLength(1);
});
test("sending waits for a recall to finish merging the draft", async () => {
  const chat = await ready();
  ensure().record.runtime!.pending.push({
    id: "queued",
    kind: "followUp",
    state: "pending",
    text: "Waiting input",
    timestamp: 1,
    attachments: [],
    references: [],
  });
  publish(ensure());
  chat.state.draft = "Draft";
  const release = deferred<void>();
  mock.invoke.mockImplementation(async (command, args) => {
    if (command === "ai_conversation_action" && args.action.type === "recall")
      await release.promise;
    return native(command, args);
  });
  const recalling = chat.recallPending();
  await flushPromises();
  await chat.send();
  expect(actionCalls("submit")).toHaveLength(0);
  expect(chat.state.draft).toBe("Draft");
  release.resolve();
  await recalling;
  expect(chat.state.draft).toBe("Waiting input\n\nDraft");
});

test("prepared assignments keep the composer busy until native acceptance", async () => {
  const chat = await ready();
  chat.state.draft = "Prepared assignment";
  let accept!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.type === "submit"
      ? new Promise((resolve) => {
          accept = () => {
            void native(command, args).then(resolve);
          };
        })
      : native(command, args),
  );
  const submitted = chat.submitPreparedAssignment(() => true);
  await flushPromises();
  expect(chat.state.submitting).toBe(true);
  await chat.send();
  expect(actionCalls("submit")).toHaveLength(1);
  accept();
  await expect(submitted).resolves.toBe(true);
  expect(chat.state.submitting).toBe(false);
});

test("completion of an earlier run cannot clear a newer queued submission's preparation", async () => {
  const chat = await ready();
  chat.state.draft = "First";
  const main = chat.send();
  await started(main);
  let accept!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.type === "enqueue"
      ? new Promise((resolve) => {
          accept = () => {
            void native(command, args).then(resolve);
          };
        })
      : native(command, args),
  );
  chat.state.draft = "Second";
  const queued = chat.send();
  await flushPromises();
  expect(chat.state.submitting).toBe(true);
  finish();
  await main;
  expect(chat.state.running).toBe(true);
  expect(chat.state.submitting).toBe(true);
  chat.state.draft = "Third";
  await chat.send();
  expect(actionCalls("submit")).toHaveLength(1);
  accept();
  await queued;
  expect(chat.state.submitting).toBe(false);
  expect(chat.state.draft).toBe("Third");
  expect(chat.state.pending[0]?.text).toBe("Second");
});
test("stop during question preparation prevents a later answer action while preserving the written draft", async () => {
  const chat = await ready();
  await chat.presentQuestion({ id: "question", prompt: "Choose" });
  chat.state.draft = "Answer";
  let save!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" && args.action.type === "draft"
      ? new Promise((resolve) => {
          save = () => {
            void native(command, args).then(resolve);
          };
        })
      : native(command, args),
  );
  const answer = chat.answerQuestion({
    questionId: "question",
    text: "Answer",
  });
  await flushPromises();
  chat.abort();
  save();
  await answer;
  expect(actionCalls("answerQuestion")).toEqual([]);
  expect(chat.state.questions[0].status).toBe("pending");
  expect(chat.state.draft).toBe("Answer");
  expect(chat.state.questionBusy).toBe(false);
});
test("an acknowledged answer can continue natively without blocking steering behind local question preparation", async () => {
  const chat = await ready();
  await chat.presentQuestion({ id: "question", prompt: "Choose" });
  chat.state.draft = "Answer";
  mock.invoke.mockImplementation(async (command, args) => {
    const result = await native(command, args);
    if (
      command === "ai_conversation_action" &&
      args.action.type === "answerQuestion"
    ) {
      const snapshot = ensure();
      snapshot.taskActive = true;
      snapshot.phase = "running";
      snapshot.actionId = args.actionId;
      snapshot.record.runtime!.events.push({
        id: "answered",
        runId: "questions",
        sequence: snapshot.record.runtime!.events.length + 1,
        type: "question_answered",
        data: { questionId: "question", answer: { text: "Answer" } },
      });
      snapshot.record.runtime!.runs.push({
        id: args.actionId,
        state: "running",
        startedAt: 1,
        usage: [],
      });
      setDraft(snapshot.record, { text: "", attachments: [], references: [] });
      publish(snapshot);
      return copy(snapshot);
    }
    return result;
  });
  const answer = chat.answerQuestion({
    questionId: "question",
    text: "Answer",
  });
  await flushPromises();
  expect(chat.state.running).toBe(true);
  expect(chat.state.questionBusy).toBe(false);
  expect(chat.state.draft).toBe("");
  chat.state.draft = "Next";
  await chat.send();
  expect(actionCalls("enqueue")).toHaveLength(1);
  finish();
  await answer;
});
test("workspace close does not reload an unavailable conversation without draft changes", async () => {
  const missing = workspaceChat("scope", "missing");
  const edited = await ready("scope", "edited");
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_subscribe" && args.conversation === "missing"
      ? Promise.reject("native.ai.conversation.invalidId")
      : native(command, args),
  );
  await missing.refresh();
  expect(missing.state.loadError).toBe("native.ai.conversation.invalidId");
  edited.state.draft = "Keep this draft";

  await expect(saveChatDrafts("scope")).resolves.toBeUndefined();
  expect(ensure("scope", "edited").record.draft).toBe("Keep this draft");

  missing.state.draft = "Do not lose this draft";
  await expect(saveChatDrafts("scope")).rejects.toBe(
    "native.ai.conversation.invalidId",
  );
  expect(missing.state.draft).toBe("Do not lose this draft");
});
test("final workspace flush rechecks earlier conversations for newly entered input", async () => {
  const first = await ready(),
    second = await ready("scope", "other");
  first.state.draft = "First";
  second.state.draft = "Second";
  let save!: () => void;
  mock.invoke.mockImplementation((command, args) =>
    command === "ai_conversation_action" &&
    args.conversation === "other" &&
    args.action.type === "draft"
      ? new Promise((resolve) => {
          save = () => {
            void native(command, args).then(resolve);
          };
        })
      : native(command, args),
  );
  const flush = saveChatDrafts("scope"),
    rejected = expect(flush).rejects.toThrow(
      "saveTheConversationBeforeClosing",
    );
  await flushPromises();
  first.state.draft = "New typing";
  save();
  await rejected;
  expect(first.state.draft).toBe("New typing");
  expect(ensure().record.draft).toBe("First");
});
test("workspace abort delegates every owner including unobserved conversations to the native scope service", async () => {
  const hidden = ensure("scope", "hidden");
  hidden.taskActive = true;
  hidden.phase = "running";
  hidden.record.runtime!.runs.push({
    id: "hidden-run",
    state: "running",
    startedAt: 1,
    usage: [],
  });
  await abortWorkspaceChats("scope");
  expect(mock.invoke).toHaveBeenCalledExactlyOnceWith(
    "ai_conversations_abort",
    { scope: "scope" },
  );
  expect(hidden.taskActive).toBe(false);
  expect(actionCalls("cancel")).toEqual([]);
});
test.each([
  [
    "persistenceFailed",
    "native.ai.conversation.saveFailed",
    "ai.theConversationCouldNotBeSavedKeepThisWorkspace",
  ],
  [
    "interrupted",
    "native.ai.request.failed",
    "ai.theResponseFailedCheckAIAccessReconnectIfYour",
  ],
  [
    "interrupted",
    "native.ai.response.idleTimeout",
    "native.ai.response.idleTimeout",
  ],
] as const)(
  "native %s failure %s keeps canonical codes and presents actionable feedback",
  async (phase, error, expected) => {
    const chat = await ready(),
      snapshot = ensure();
    snapshot.phase = phase;
    snapshot.error = error;
    publish(snapshot);
    expect(chat.state.error).toBe(expected);
    expect(snapshot.error).toBe(error);
  },
);
test.each([
  ["native.ai.protocol.invalidData", "native.ai.protocol.invalidData"],
  [
    "native.ai.protocol.providerRejected",
    "native.ai.protocol.providerRejected",
  ],
  [
    "native.ai.protocol.incompleteStream",
    "native.ai.protocol.incompleteStream",
  ],
  ["native.ai.protocol.unsupported", "native.ai.protocol.unsupported"],
  ["PRIVATE_PROVIDER_BODY", "ai.theResponseFailedCheckAIAccessReconnectIfYour"],
])(
  "native model failure %s never exposes provider response bodies",
  async (error, expected) => {
    const chat = await ready(),
      snapshot = ensure();
    snapshot.phase = "interrupted";
    snapshot.error = error;
    snapshot.record.runtime!.events.push(
      {
        id: "start",
        runId: "run",
        sequence: 1,
        type: "work_block_start",
        data: { workId: "work", startMessageCount: 0, startedAt: 1 },
      },
      {
        id: "end",
        runId: "run",
        sequence: 2,
        type: "work_block_end",
        data: {
          workId: "work",
          startMessageCount: 0,
          messageCount: 0,
          durationMs: 1,
          outcome: "error",
        },
      },
    );
    publish(snapshot);
    expect(chat.state.error).toBe(expected);
    expect(chat.state.workBlocks.at(-1)?.outcome).toBe("error");
    expect(snapshot.error).toBe(error);
  },
);
test("only saved summaries appear in their own activity, never as original messages", async () => {
  const snapshot = ensure();
  const runtime = snapshot.record.runtime!;
  runtime.events.push({
    id: "start",
    runId: "current",
    sequence: 1,
    type: "work_block_start",
    data: { workId: "current", startedAt: 1, startMessageCount: 0 },
  });
  snapshot.taskActive = true;
  snapshot.actionId = "current";
  snapshot.phase = "running";
  runtime.checkpoint = {
    runId: "earlier",
    sourceCount: 0,
    summary: "Previous summary",
  };
  const chat = await ready();
  expect(chat.state.activeWork?.summary).toBeUndefined();
  runtime.checkpoint = {
    runId: "current",
    sourceCount: 0,
    summary: "Keep revision 3",
  };
  runtime.events.push({
    id: "summary",
    runId: "current",
    sequence: 2,
    type: "context_compacted",
    data: { sourceCount: 2 },
  });
  snapshot.phase = "persistenceFailed";
  publish(snapshot);
  expect(chat.state.activeWork?.summary).toBeUndefined();
  snapshot.phase = "running";
  publish(snapshot);
  expect(chat.state.activeWork?.summary).toBe("Keep revision 3");
  snapshot.taskActive = false;
  snapshot.phase = "idle";
  runtime.events.push({
    id: "end",
    runId: "current",
    sequence: 3,
    type: "work_block_end",
    data: {
      workId: "current",
      startMessageCount: 0,
      messageCount: 0,
      durationMs: 1200,
      outcome: "complete",
    },
  });
  publish(snapshot);
  expect(chat.state.workBlocks[0]?.summary).toBe("Keep revision 3");
  expect(chat.state.transcript).toEqual([]);
});
test("summary progress follows the current run across segments and reattachment", async () => {
  const snapshot = ensure();
  snapshot.taskActive = true;
  snapshot.phase = "running";
  snapshot.actionId = "run";
  const events = snapshot.record.runtime!.events;
  function append(type: string, kind: string, runId = "run") {
    const sequence = events.length + 1;
    events.push({
      id: String(sequence),
      runId,
      sequence,
      type,
      data: { kind },
    });
  }
  append("model_intent", "compaction", "previous");
  append("model_intent", "compaction");
  append("model_completed", "compaction");
  append("model_intent", "compaction");
  append("model_completed", "comment");
  const chat = await ready();
  expect(chat.state.compactionPart).toBe(2);

  append("model_completed", "compaction");
  publish(snapshot);
  expect(chat.state.compactionPart).toBe(2);
  append("model_intent", "main");
  publish(snapshot);
  expect(chat.state.compactionPart).toBeUndefined();

  append("model_intent", "compaction");
  publish(snapshot);
  expect(chat.state.compactionPart).toBe(1);
  append("context_compacted", "compaction");
  publish(snapshot);
  expect(chat.state.compactionPart).toBeUndefined();

  append("model_intent", "compaction");
  snapshot.taskActive = false;
  snapshot.phase = "interrupted";
  publish(snapshot);
  expect(chat.state.compactionPart).toBeUndefined();
});

test("native wall-clock work starts retain their live monotonic age across reattachment", async () => {
  vi.useFakeTimers({ now: 100000 });
  const snapshot = ensure();
  snapshot.taskActive = true;
  snapshot.phase = "running";
  snapshot.actionId = "run";
  snapshot.record.runtime!.events.push({
    id: "start",
    runId: "run",
    sequence: 1,
    type: "work_block_start",
    data: { workId: "run", startedAt: 99000, startMessageCount: 0 },
  });
  const chat = await ready();
  const anchor = chat.state.activeWork!.startedAt;
  expect(performance.now() - anchor).toBeCloseTo(1000);
  await vi.advanceTimersByTimeAsync(3000);
  await chat.refresh();
  expect(chat.state.activeWork!.startedAt).toBeCloseTo(anchor);
  expect(performance.now() - chat.state.activeWork!.startedAt).toBeCloseTo(
    4000,
  );
});
test("older pages retain originals across descendant updates and are cleared on a branch change", async () => {
  const snapshot = ensure();
  snapshot.messageOffset = 1;
  snapshot.messageEntryIds = ["recent"];
  snapshot.selectedEntryId = "recent";
  snapshot.historyBefore = "recent";
  snapshot.eventOffset = 1;
  snapshot.contextEstimate = {
    tokens: 500,
    window: 4096,
    threshold: 2304,
    messageCount: 2,
  };
  snapshot.record.messages = [
    { role: "user", content: "Recent", timestamp: 2 },
  ];
  let descendant = true;
  mock.invoke.mockImplementation((command, args) => {
    if (command === "ai_conversation_ancestor")
      return Promise.resolve(descendant);
    if (command === "ai_conversation_history" && args.before === "newer")
      return Promise.resolve({
        metadata: { id: "chat", revision: 1, selectedEntryId: "newer" },
        entries: [
          {
            version: 1,
            id: "recent",
            parentId: "end",
            type: "message",
            data: {
              message: { role: "user", content: "Recent", timestamp: 2 },
            },
          },
        ],
        nextBefore: "recent",
        messageOffset: 1,
        eventOffset: 1,
      });
    if (command === "ai_conversation_history")
      return Promise.resolve({
        metadata: { id: "chat", revision: 0, selectedEntryId: "recent" },
        entries: [
          {
            version: 1,
            id: "earlier",
            parentId: null,
            type: "message",
            data: {
              message: { role: "user", content: "Earlier", timestamp: 1 },
            },
          },
          {
            version: 1,
            id: "summary",
            parentId: "earlier",
            type: "compaction",
            data: { runId: "previous", summary: "Keep the old revision" },
          },
          {
            version: 1,
            id: "end",
            parentId: "summary",
            type: "event",
            data: {
              id: "end",
              runId: "previous",
              sequence: 1,
              type: "work_block_end",
              data: {
                workId: "previous",
                startMessageCount: 0,
                messageCount: 1,
                durationMs: 200,
                outcome: "complete",
              },
            },
          },
        ],
        nextBefore: null,
        messageOffset: 0,
        eventOffset: 0,
      });
    return native(command, args);
  });
  const chat = await ready();
  expect(chat.state.transcript.map((message) => message.content)).toEqual([
    "Recent",
  ]);
  expect(chat.state.contextUsage?.().used).toBe(500);
  await chat.loadOlder();
  expect(chat.state.contextUsage?.().used).toBe(500);
  expect(chat.state.workBlocks[0]?.summary).toBe("Keep the old revision");
  expect(chat.state.transcript.map((message) => message.content)).toEqual([
    "Earlier",
    "Recent",
  ]);
  expect(chat.state.historyBefore).toBeNull();
  snapshot.selectedEntryId = "newer";
  snapshot.messageEntryIds = ["recent", "newer"];
  snapshot.record.messages.push({
    role: "user",
    content: "Newer",
    timestamp: 3,
  });
  publish(snapshot);
  await flushPromises();
  expect(chat.state.transcript.map((message) => message.content)).toEqual([
    "Earlier",
    "Recent",
    "Newer",
  ]);
  expect(chat.state.workBlocks[0]?.summary).toBe("Keep the old revision");
  descendant = false;
  snapshot.contextEstimate = undefined;
  snapshot.eventOffset = 0;
  snapshot.selectedEntryId = "branch";
  snapshot.messageEntryIds = ["branch"];
  snapshot.messageOffset = 1;
  snapshot.record.messages = [
    { role: "user", content: "Other branch", timestamp: 4 },
  ];
  publish(snapshot);
  await flushPromises();
  expect(chat.state.transcript.map((message) => message.content)).toEqual([
    "Other branch",
  ]);
  expect(chat.state.workBlocks).toEqual([]);
  expect(chat.state.contextUsage?.().used).toBeUndefined();
});

test("workspace abort works without any frontend workspace cache", async () => {
  await abortWorkspaceChats("unobserved");
  expect(mock.invoke).toHaveBeenCalledExactlyOnceWith(
    "ai_conversations_abort",
    { scope: "unobserved" },
  );
});
