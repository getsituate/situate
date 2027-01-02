import { effectScope, reactive, shallowReactive, watch } from "vue";
import { estimatedContextTokens } from "./context-usage";
import { projectHistory, rebaseHistoryEvent } from "./conversation-history";
import { invoke } from "@tauri-apps/api/core";
import { isRetiredSetupQuestion } from "../onboarding/questions";
import {
  workBlocks,
  type WorkBlock,
  type ActiveWorkBlock,
} from "./work-blocks";
import type { AgentMessage, UserMessage } from "./contracts";
import {
  readQuestion,
  retainedQuestions,
  validateAnswer,
  type ConversationQuestion,
  type QuestionResponse,
  type RetainedQuestion,
} from "./question";
import {
  mergeReferences,
  referenceKey,
  validReference,
  type ContentReference,
} from "../files/content-reference";
import {
  emptyRuntime,
  type AttachmentRef,
  type PendingInput,
  type PendingKind,
  type ToolActivity,
  type ConversationRuntime,
} from "./queue-runtime";
import { storePastedImages, type FileSelection } from "./attachment-runtime";
import { workspaceAiSettings } from "./settings";
import { provisionalTitle } from "./title-runtime";
import { modelRequestError } from "./request-errors";
import { pluginNotices, type PluginNotice } from "./plugin-notices";
import {
  readConversationList,
  readConversationRecord,
  conversationSummary,
  compareConversations,
  developmentUuidPattern,
  type ConversationRecord,
  type ConversationSummary,
  type PluginDevelopment,
} from "./conversation-record";
import {
  getStatus,
  listConnections,
  selectConversationModel,
  selectConversationThinking,
  type ConversationModel,
  type Status,
} from "./api";
import {
  NativeConversation,
  type ConversationSnapshot,
  type ConversationInput,
  type ConversationAction,
} from "./native-conversation";
import { conversationFeedback } from "./chat-feedback";
import { unreadReplies } from "./unread-replies";
import { ownsDictation, pendingDictation } from "../dictation/runtime";
import type { DictationDraft } from "../dictation/draft";
import { captureIncident } from "../errors/runtime";

export interface ChatState extends DictationDraft {
  questions: RetainedQuestion[];
  questionBusy: boolean;
  questionAnnouncement?: { id: string; prompt: string };
  questionActionPending?: string;
  ephemeral: boolean;
  hydrated: boolean;
  replyTarget?: { entry: string; token: string };
  loadError?: unknown;
  pluginNotices?: PluginNotice[];
  pluginNoticeAnnouncement?: PluginNotice;
  development?: PluginDevelopment;
  switchingMode?: boolean;
  draftAttachments: AttachmentRef[];
  draftReferences: ContentReference[];
  readonly runReferences: readonly ContentReference[];
  pending: PendingInput[];
  recalling?: boolean;
  startingInputId?: string;
  outgoing?: { id: string; message: UserMessage };
  transcript: AgentMessage[];
  historyBefore?: string | null;
  messageOffset?: number;
  historyLoading?: boolean;
  workBlocks: WorkBlock[];
  recoveryFocus?: string;
  activeWork?: ActiveWorkBlock;
  toolActivity: ToolActivity[];
  compactionPart?: number;
  contextUsage?: () => {
    used?: number;
    estimate?: ConversationSnapshot["contextEstimate"];
  };
  activityComment: string;
  activityError: unknown;
  attachmentBusy: boolean;
  title: string;
  messages: { role: string; text: string }[];
  error: unknown;
  running: boolean;
  submitting: boolean;
  selectingModel: boolean;
  selectionError: unknown;
  selectionUncertain: boolean;
  status: Status | null;
}

interface Session {
  state: ChatState;
  notify: ReturnType<typeof conversationFeedback>;
  record?: ConversationRecord;
  historyPrefix?: {
    record: ConversationRecord;
    messageIds: (string | undefined)[];
    summaries: Map<string, string>;
    offset: number;
    tip: string;
    before: string | null;
  };
  projectionVersion?: number;
  runtime: ConversationRuntime;
  client: NativeConversation;
  draftBase: ConversationInput;
  writingDraft?: { input: ConversationInput; version: number };
  retainInitialDraft?: boolean;
  recoveredDraft?: boolean;
  draftVersion: number;
  restoringDraft: boolean;
  draftTimer?: ReturnType<typeof setTimeout>;
  stopWatching?: () => void;
  draftWrites: Promise<void>;
  revealRecovery?: () => void;
  attachmentWrites: Promise<void>;
  completion?: Promise<void>;
  inputCompletion?: Promise<void>;
  selectionCompletion?: Promise<boolean>;
  loading?: Promise<void>;
  questionSubmitting: boolean;
  actionError?: unknown;
  draftTitle?: string;
  ephemeralDevelopment?: PluginDevelopment;
  submissionId?: string;
  submissionInput?: ConversationInput;
  submissionVersion?: number;
  optimisticSubmit?: boolean;
  preparation?: AbortController;
  disposed: boolean;
  deletion?: Promise<void>;
  statusVersion: number;
  statusCompletion?: Promise<void>;
  draftModel?: ConversationModel;
  draftThinking?: { value: string; expected: ConversationModel };
  refreshAfterSelection?: boolean;
  creationAttempted?: boolean;
  initialInput?: ConversationInput;
  preparedSubmitted?: boolean;
  preparedSubmission?: {
    id: string;
    action: ConversationAction;
    generation?: string;
  };
  preparedSubmitting?: Promise<boolean>;
  initialConversation?: {
    title: string;
    draft: string;
    runtime: ConversationRuntime;
    development?: PluginDevelopment;
    developmentPaused?: true;
  };
}
interface ArchiveChange {
  request: { archived: boolean };
  writing?: Promise<boolean>;
  failed: boolean;
}
type ListCursor = Pick<ConversationSummary, "id" | "lastUserMessageAt">;
const conversationPageSize = 30;
function connectionInventory(scope: string) {
  const state = shallowReactive<{
    result?: "empty" | "present" | "unreadable";
    checking: boolean;
  }>({ checking: false });
  let pending: Promise<void> | undefined;
  function check() {
    if (pending) return pending;
    state.checking = true;
    const request = listConnections(scope)
      .then((connections) => {
        if (pending === request)
          state.result = connections.length ? "present" : "empty";
      })
      .catch(() => {
        if (pending === request) state.result = "unreadable";
      })
      .finally(() => {
        if (pending === request) {
          pending = undefined;
          state.checking = false;
        }
      });
    pending = request;
    return request;
  }
  return {
    state,
    check,
    refreshIfChecked() {
      if (!pending && !state.result) return;
      pending = undefined;
      state.result = undefined;
      return check();
    },
  };
}
interface WorkspaceChats {
  unread: ReturnType<typeof unreadReplies>;
  archiveChanges: Map<string, ArchiveChange>;
  connectionInventory: ReturnType<typeof connectionInventory>;
  state: {
    conversations: ConversationSummary[];
    activeConversationIds: Set<string>;
    deletedConversationIds: Set<string>;
    selected: string;
    loading: boolean;
    creating: boolean;
    loaded: boolean;
    hasMore: boolean;
    archive: {
      open: boolean;
      loaded: boolean;
      loading: boolean;
      hasMore: boolean;
    };
    error: unknown;
  };
  sessions: Map<string, Session>;
  listVersion: number;
  archiveVersion: number;
  cursors: { active?: ListCursor; archive?: ListCursor };
  loadedPages: { active: number; archive: number };
  activityVersion: number;
}
const workspaces = new Map<string, WorkspaceChats>();
function workspace(scope: string): WorkspaceChats {
  let value = workspaces.get(scope);
  if (!value) {
    value = {
      unread: unreadReplies(scope),
      state: reactive({
        conversations: [],
        activeConversationIds: new Set<string>(),
        deletedConversationIds: new Set<string>(),
        selected: "legacy",
        loading: false,
        creating: false,
        loaded: false,
        hasMore: false,
        archive: { open: false, loaded: false, loading: false, hasMore: false },
        error: null,
      }),
      sessions: shallowReactive(new Map()),
      archiveChanges: shallowReactive(new Map()),
      connectionInventory: connectionInventory(scope),
      listVersion: 0,
      archiveVersion: 0,
      cursors: {},
      loadedPages: { active: 0, archive: 0 },
      activityVersion: 0,
    };
    workspaces.set(scope, value);
  }
  return value;
}
function display(message: AgentMessage): { role: string; text: string } {
  return {
    role: message.role,
    text:
      typeof message.content === "string"
        ? message.content
        : message.content
            .filter((block) => block.type === "text")
            .map((block) => block.text)
            .join("\n"),
  };
}
function updateSummary(
  owner: WorkspaceChats,
  record: ConversationRecord,
  created = false,
): void {
  if (
    record.development &&
    !record.development.originConversationId &&
    record.titleInput === "" &&
    !record.messages.length &&
    !record.runtime?.runs.length &&
    !record.runtime?.events.length
  )
    return;
  const summary = conversationSummary(record);
  const index = owner.state.conversations.findIndex(
    (item) => item.id === record.id,
  );
  if (index < 0) {
    if (!created) return;
    owner.state.conversations.push(summary);
  } else {
    const previous = owner.state.conversations[index]!;
    owner.state.conversations[index] = {
      ...summary,
      lastUserMessageAt:
        summary.lastUserMessageAt ?? previous.lastUserMessageAt,
      archived: previous.archived,
    };
  }
  owner.state.conversations.sort(compareConversations);
}
export function workspaceConversations(scope: string) {
  const owner = workspace(scope);
  function readList() {
    return invoke("ai_conversations", { scope }).then(readConversationList);
  }
  function confirmedArchive(conversation: string, archived: boolean) {
    const item = owner.state.conversations.find(
      (item) => item.id === conversation,
    );
    if (item) item.archived = archived;
    // A listing already in flight can still carry the previous archive status.
    if (owner.state.loading || owner.state.archive.loading)
      void inventory.refresh();
  }
  async function writeArchive(conversation: string, change: ArchiveChange) {
    const current = () =>
      workspaces.get(scope) === owner &&
      owner.archiveChanges.get(conversation) === change;
    try {
      while (current()) {
        const archived = change.request.archived;
        let saved = true;
        let confirmed = archived;
        try {
          await invoke("ai_conversation_archive", {
            scope,
            conversation,
            archived,
          });
        } catch (error) {
          const item = await readList()
            .then((list) => list.find((item) => item.id === conversation))
            .catch(() => undefined);
          if (!current()) return false;
          if (!item) throw error;
          confirmed = !!item.archived;
          saved = false;
          if (change.request.archived === archived) {
            // Reading the value back does not confirm that the write was durable.
            confirmedArchive(conversation, confirmed);
            throw error;
          }
        }
        if (!current()) return false;
        confirmedArchive(conversation, confirmed);
        if (change.request.archived === confirmed) {
          owner.archiveChanges.delete(conversation);
          return saved;
        }
      }
      return false;
    } catch (error) {
      change.failed = true;
      throw error;
    } finally {
      change.writing = undefined;
    }
  }
  async function loadPage(
    archived: boolean,
    mode: "refresh" | "open" | "more",
  ): Promise<void> {
    const append = mode === "more";
    const state = archived ? owner.state.archive : owner.state;
    const generation = archived ? "archiveVersion" : "listVersion";
    const partition = archived ? "archive" : "active";
    let after = append ? owner.cursors[partition] : undefined;
    if (append && (!after || state.loading)) return;
    const pages = append ? 1 : Math.max(1, owner.loadedPages[partition]);
    const idsAtStart = append
      ? undefined
      : new Set(owner.state.conversations.map((item) => item.id));
    let loaded = 0;
    const version = ++owner[generation];
    const current = () =>
      version === owner[generation] && workspaces.get(scope) === owner;
    state.loading = true;
    try {
      const rows: ConversationSummary[] = [];
      for (let index = 0; index < pages; index++) {
        const list = readConversationList(
          await invoke("ai_conversations", { scope, archived, after }),
        ).filter((item) => !!item.archived === archived);
        if (!current()) return;
        const page = list.slice(0, conversationPageSize);
        rows.push(...page);
        loaded++;
        const last = page.at(-1);
        after =
          list.length > conversationPageSize && last
            ? { id: last.id, lastUserMessageAt: last.lastUserMessageAt }
            : undefined;
        if (!after) break;
      }
      state.hasMore = !!after;
      owner.cursors[partition] = after;
      owner.loadedPages[partition] =
        (append ? owner.loadedPages[partition] : 0) + loaded;
      const next = new Map(
        owner.state.conversations
          .filter(
            (item) =>
              !idsAtStart?.has(item.id) ||
              !!item.archived !== archived ||
              owner.archiveChanges.has(item.id),
          )
          .map((item) => [item.id, item]),
      );
      const retained = rows.filter(
        (item) => !owner.state.deletedConversationIds.has(item.id),
      );
      for (const item of retained) {
        const previous = next.get(item.id);
        if (previous && owner.archiveChanges.has(item.id)) continue;
        const record = owner.sessions.get(item.id)?.record;
        const newer =
          record && record.revision > item.revision
            ? conversationSummary(record)
            : undefined;
        next.set(
          item.id,
          newer
            ? {
                ...newer,
                lastUserMessageAt:
                  newer.lastUserMessageAt ?? item.lastUserMessageAt,
                archived: item.archived,
              }
            : item,
        );
      }
      owner.state.conversations = [...next.values()].sort(compareConversations);
      await owner.unread.observe(retained, mode === "refresh" && !archived);
      if (!current()) return;
      state.loaded = true;
      if (!archived) owner.state.error = null;
    } catch (error) {
      if (current()) {
        if (!archived) owner.state.error = error;
        captureIncident(
          "conversation",
          error,
          scope,
          mode === "refresh" && !archived,
        );
        throw error;
      }
    } finally {
      if (current()) state.loading = false;
    }
  }
  const inventory = {
    state: owner.state,
    get visibleConversations(): ConversationSummary[] {
      return owner.state.conversations.map((item) => {
        const change = owner.archiveChanges.get(item.id);
        return change && !change.failed
          ? { ...item, archived: change.request.archived }
          : item;
      });
    },
    get archiveRetries(): ReadonlyMap<string, boolean> {
      return new Map(
        [...owner.archiveChanges].flatMap(([id, change]) =>
          change.failed ? [[id, change.request.archived] as const] : [],
        ),
      );
    },
    async refresh(): Promise<void> {
      if (owner.state.creating) return;
      await Promise.allSettled([
        owner.unread.ready,
        loadPage(false, "refresh"),
        ...(owner.state.archive.open ? [loadPage(true, "refresh")] : []),
      ]);
    },
    async setArchiveOpen(open: boolean): Promise<void> {
      if (
        owner.state.archive.open === open &&
        (!open || owner.state.archive.loading || owner.state.archive.loaded)
      )
        return;
      owner.state.archive.open = open;
      if (open) {
        owner.state.archive.loaded = false;
        await loadPage(true, "open");
      } else {
        ++owner.archiveVersion;
        owner.state.archive.loading = false;
      }
    },
    loadMore(archived: boolean): Promise<void> {
      if (archived && !owner.state.archive.open) return Promise.resolve();
      return loadPage(archived, "more");
    },
    async setArchived(
      conversation: string,
      archived: boolean,
    ): Promise<boolean> {
      const item = owner.state.conversations.find(
        (item) => item.id === conversation,
      );
      if (!item || owner.sessions.get(conversation)?.deletion) return false;
      const request = { archived };
      let change = owner.archiveChanges.get(conversation);
      if (change) change.request = request;
      else {
        if (!!item.archived === archived) return false;
        change = shallowReactive<ArchiveChange>({ request, failed: false });
        owner.archiveChanges.set(conversation, change);
      }
      if (!change.writing) {
        change.failed = false;
        change.writing = writeArchive(conversation, change);
      }
      const latest = () =>
        change.request === request && workspaces.get(scope) === owner;
      try {
        return (await change.writing) && latest();
      } catch (error) {
        if (latest()) throw error;
        return false;
      }
    },
    openedTitle(id: string): string | undefined {
      const state = owner.sessions.get(id)?.state;
      return state?.hydrated ? state.title : undefined;
    },
    isLocalDraft(id: string): boolean {
      return owner.sessions.get(id)?.state.ephemeral === true;
    },
    draftsOutsidePage(listed: ReadonlySet<string>): string[] {
      const ids: string[] = [];
      for (const [id, session] of owner.sessions) {
        if (listed.has(id) || session.deletion || session.state.ephemeral)
          continue;
        const state = session.state;
        if (
          state.draft ||
          state.draftAttachments.length ||
          state.draftReferences.length ||
          state.attachmentBusy ||
          state.submitting ||
          state.unsaved ||
          ownsDictation(scope, id) ||
          pendingDictation(scope, id)
        )
          ids.push(id);
      }
      return ids;
    },
    async recoverMissingDraft(
      id: string,
      current: () => boolean,
      reveal?: (id: string) => void,
    ): Promise<string | undefined> {
      const session = owner.sessions.get(id);
      if (!current() || session?.state.ephemeral || session?.deletion) return;
      // Collapsed archives and failed archive writes can both leave stale rows.
      const cached = owner.state.conversations.findIndex(
        (item) => item.id === id,
      );
      if (cached >= 0) {
        const archive = owner.archiveChanges.get(id);
        if (archive?.writing) return;
        if (archive?.failed) owner.archiveChanges.delete(id);
        else if (
          owner.state.archive.open ||
          !owner.state.conversations[cached]?.archived
        )
          return;
        owner.state.conversations.splice(cached, 1);
      }
      if (!session) return;
      // A deletion can arrive while a draft is still waiting for its save
      // timer. Let an interrupted send restore its input before moving it.
      for (;;) {
        const dictation = pendingDictation(scope, id);
        const { inputCompletion, attachmentWrites, draftWrites } = session;
        await Promise.allSettled([
          dictation,
          inputCompletion,
          attachmentWrites,
          draftWrites,
        ]);
        if (session.disposed || session.deletion || !current()) return;
        if (
          pendingDictation(scope, id) === dictation &&
          session.inputCompletion === inputCompletion &&
          session.attachmentWrites === attachmentWrites &&
          session.draftWrites === draftWrites
        )
          break;
      }
      if (
        owner.sessions.get(id) !== session ||
        owner.state.conversations.some((item) => item.id === id)
      )
        return;
      const { draft, draftAttachments, draftReferences, draftSelection } =
        session.state;
      let replacement: string | undefined;
      const stored =
        (session.client.snapshot
          ? session.client.snapshot.draftStored
          : session.recoveredDraft && session.record) &&
        sameInput(
          {
            text: draft,
            attachments: draftAttachments,
            references: draftReferences,
          },
          nativeDraft(session),
        );
      if (
        !stored &&
        (draft || draftAttachments.length || draftReferences.length)
      ) {
        replacement = crypto.randomUUID();
        const replacementChat = workspaceChat(scope, replacement);
        const recovered = replacementChat.state;
        recovered.ephemeral = true;
        recovered.draft = draft;
        recovered.draftAttachments = [...draftAttachments];
        recovered.draftReferences = [...draftReferences];
        recovered.draftSelection = draftSelection;
        replacementChat.persistRecoveredDraft(reveal);
      }
      session.disposed = true;
      clearTimeout(session.draftTimer);
      session.stopWatching?.();
      session.client.dispose();
      owner.sessions.delete(id);
      return replacement;
    },
    async create(): Promise<string | undefined> {
      if (owner.state.creating) return;
      const id = crypto.randomUUID();
      workspaceChat(scope, id).state.ephemeral = true;
      return id;
    },
    async createDevelopment(pluginId?: string): Promise<string | undefined> {
      const id = await this.create();
      if (!id || workspaces.get(scope) !== owner) return;
      const { t } = await import("@situate/localization");
      if (workspaces.get(scope) !== owner) return;
      const state = workspaceChat(scope, id).state;
      state.development = Object.freeze({
        version: 2,
        ...(pluginId ? { pluginId } : {}),
      });
      state.title = pluginId
        ? t("pluginDevelopment.furtherTitle", { plugin: pluginId })
        : t("pluginDevelopment.newTitle");
      return id;
    },
    select(id: string): void {
      if (owner.state.conversations.some((item) => item.id === id))
        owner.state.selected = id;
    },
    async refreshActivity(): Promise<void> {
      const version = ++owner.activityVersion;
      const current = () =>
        version === owner.activityVersion && workspaces.get(scope) === owner;
      try {
        const active = await invoke<string[]>("ai_conversations_activity", {
          scope,
        });
        if (current()) owner.state.activeConversationIds = new Set(active);
      } catch (error) {
        if (current()) captureIncident("conversation", error, scope, false);
      }
    },
    unread(id: string): boolean {
      return owner.unread.has(id);
    },
    get hasUnread() {
      return owner.state.conversations.some(
        (item) => !item.archived && owner.unread.has(item.id),
      );
    },
    running(id: string): boolean {
      return owner.state.activeConversationIds.has(id);
    },
  };
  return inventory;
}

function sameInput(left: ConversationInput, right: ConversationInput): boolean {
  return canonicalMessages(left) === canonicalMessages(right);
}
function recordInput(record?: ConversationRecord): ConversationInput {
  return {
    text: record?.draft ?? "",
    attachments: record?.runtime?.draftAttachments ?? [],
    references: record?.runtime?.draftReferences ?? [],
  };
}
function compactionPart(snapshot: ConversationSnapshot): number | undefined {
  if (
    !snapshot.taskActive ||
    snapshot.phase !== "running" ||
    !snapshot.actionId
  )
    return;

  // A completion ends one segment, not necessarily the whole summary.
  let part = 0;
  for (const event of snapshot.record.runtime?.events ?? []) {
    if (event.runId !== snapshot.actionId) continue;
    if (event.type === "context_compacted" || event.type === "work_block_end")
      part = 0;
    if (event.type !== "model_intent") continue;
    const kind = (event.data as { kind?: string } | null)?.kind;
    if (kind === "compaction") part++;
    if (kind === "main") part = 0;
  }
  return part || undefined;
}

function nativeDraft(session: Session): ConversationInput {
  return session.client.snapshot
    ? recordInput(session.client.snapshot.record)
    : session.draftBase;
}
export function workspaceChat(
  scope: string,
  conversation = "legacy",
  initialRecord?: ConversationRecord,
) {
  const owner = workspace(scope);
  let session = owner.sessions.get(conversation);
  if (!session) {
    const state = shallowReactive<ChatState>({
      questions: [],
      questionBusy: false,
      ephemeral: false,
      hydrated: false,
      pluginNotices: [],
      draft: "",
      draftSelection: null,
      dictationNotice: null,
      dictationInserted: 0,
      draftAttachments: [],
      draftReferences: [],
      get runReferences() {
        return mergeReferences(
          session?.runtime.runs.flatMap((run) => run.references ?? []) ?? [],
        );
      },
      pending: [],
      transcript: [],
      workBlocks: [],
      toolActivity: [],
      activityComment: "",
      activityError: "",
      attachmentBusy: false,
      title: "",
      messages: [],
      error: "",
      running: false,
      submitting: false,
      unsaved: false,
      selectingModel: false,
      selectionError: "",
      selectionUncertain: false,
      status: null,
    });
    session = {
      state,
      notify: conversationFeedback(state, (token) =>
        owner.unread.update(conversation, token),
      ),
      runtime: emptyRuntime(),
      draftBase: recordInput(),
      draftVersion: 0,
      restoringDraft: false,
      draftWrites: Promise.resolve(),
      attachmentWrites: Promise.resolve(),
      questionSubmitting: false,
      disposed: false,
      statusVersion: 0,
      client: new NativeConversation(
        scope,
        conversation,
        (snapshot) => project(snapshot),
        (error) => {
          if (live()) {
            current.actionError = error;
            current.state.error = error;
            current.state.unsaved =
              current.client.hasUncertainAction ||
              current.client.snapshot?.phase === "persistenceFailed";
          }
        },
      ),
    };
    owner.sessions.set(conversation, session);
  }
  const current = session;
  const live = () =>
    !current.disposed && !current.deletion && workspaces.get(scope) === owner;
  const input = (): ConversationInput => ({
    text: current.state.draft,
    attachments: [...current.state.draftAttachments],
    references: [...current.state.draftReferences],
  });
  function setInput(value: ConversationInput) {
    current.restoringDraft = true;
    current.state.draft = value.text;
    current.state.draftAttachments = [...value.attachments];
    current.state.draftReferences = [...value.references];
    current.restoringDraft = false;
  }
  function pendingQuestion() {
    return current.state.questions.find(
      (question) =>
        question.status === "pending" &&
        !isRetiredSetupQuestion(scope, conversation, question),
    );
  }
  function pendingQuestionAction() {
    const question = current.state.questions.find(
      (question) => question.id === current.state.questionActionPending,
    );
    return question && isRetiredSetupQuestion(scope, conversation, question)
      ? undefined
      : current.state.questionActionPending;
  }
  function historyWithIds(entries: Parameters<typeof projectHistory>[0]) {
    return {
      ...projectHistory(entries),
      messageIds: entries
        .filter((entry) => entry.type === "message")
        .map((entry) => entry.id),
    };
  }
  function project(snapshot: ConversationSnapshot) {
    if (!live()) return;
    const prefix = current.historyPrefix;
    const tip = snapshot.selectedEntryId;
    if (prefix && tip && prefix.tip !== tip) {
      const version = (current.projectionVersion =
        (current.projectionVersion ?? 0) + 1);
      void current.client
        .ancestor(prefix.tip, tip)
        .then(async (ancestor) => {
          if (!live() || version !== current.projectionVersion) return;
          if (!ancestor) current.historyPrefix = undefined;
          else {
            let before: string | null = tip;
            const missing: ReturnType<typeof historyWithIds>[] = [];
            while (before) {
              const page = await current.client.history(before);
              if (!live() || version !== current.projectionVersion) return;
              if (page.metadata.selectedEntryId !== tip) return;
              const boundary = page.entries.findIndex(
                (entry) => entry.id === prefix.tip,
              );
              missing.unshift(
                historyWithIds(
                  boundary < 0
                    ? page.entries
                    : page.entries.slice(boundary + 1),
                ),
              );
              if (boundary >= 0) break;
              before = page.nextBefore;
              if (!before) throw new Error("native.ai.conversation.conflict");
            }
            prefix.record.messages.push(
              ...missing.flatMap((page) => page.messages),
            );
            prefix.messageIds.push(
              ...missing.flatMap((page) => page.messageIds),
            );
            prefix.record.runtime!.events.push(
              ...missing.flatMap((page) => page.events),
            );
            for (const page of missing)
              for (const [run, summary] of page.summaries)
                prefix.summaries.set(run, summary);
            prefix.tip = tip;
          }
          projectRecord(snapshot);
        })
        .catch((error) => {
          if (live()) current.state.error = error;
        });
      return;
    }
    projectRecord(snapshot);
  }
  function projectRecord(snapshot: ConversationSnapshot, hydrating = false) {
    if (!live()) return;
    const source = snapshot.record;
    const prefix = current.historyPrefix;
    const offset = prefix?.offset ?? snapshot.messageOffset ?? 0;
    const runtime = source.runtime ?? emptyRuntime();
    const events = [
      ...new Map(
        [...(prefix?.record.runtime?.events ?? []), ...runtime.events].map(
          (event) => [JSON.stringify([event.runId, event.id]), event],
        ),
      ).values(),
    ];
    const prefixLength = (snapshot.messageOffset ?? 0) - offset;
    const record = prefix
      ? {
          ...source,
          messages: [
            ...prefix.record.messages.slice(0, prefixLength),
            ...source.messages,
          ],
          runtime: { ...runtime, events },
        }
      : source;
    if (prefix) {
      prefix.record = record;
      prefix.messageIds = [
        ...prefix.messageIds.slice(0, prefixLength),
        ...(snapshot.messageEntryIds ?? source.messages.map(() => undefined)),
      ];
    }
    const presentedRuntime = {
      ...(record.runtime ?? emptyRuntime()),
      events: events.map((event) => rebaseHistoryEvent(event, offset)),
    };
    current.state.historyBefore = prefix
      ? prefix.before
      : snapshot.historyBefore;
    current.state.messageOffset = offset;
    const previousQuestions = current.state.questions;
    const local = input();
    const replaceDraft =
      !current.optimisticSubmit &&
      (!current.writingDraft ||
        current.writingDraft.version === current.draftVersion) &&
      (sameInput(local, current.draftBase) ||
        (current.submissionInput !== undefined &&
          current.submissionVersion === current.draftVersion &&
          sameInput(local, current.submissionInput)));
    const incoming = recordInput(record);
    if (
      !current.record ||
      replaceDraft ||
      sameInput(local, incoming) ||
      (current.writingDraft && sameInput(current.writingDraft.input, incoming))
    ) {
      current.draftBase = incoming;
    }
    current.record = record;
    current.runtime = presentedRuntime;
    current.state.loadError = undefined;
    current.state.development = record.development
      ? Object.freeze({ ...record.development })
      : undefined;
    current.state.title = record.title;
    current.state.running = snapshot.taskActive || current.state.submitting;
    current.state.questionBusy =
      (snapshot.questionBusy ?? false) || current.questionSubmitting;
    current.state.unsaved =
      snapshot.phase === "persistenceFailed" ||
      current.client.hasUncertainAction;
    const error = snapshot.draftTooLarge
      ? "native.ai.conversation.tooLargeToSave"
      : (snapshot.error ?? current.actionError ?? "");
    current.state.activityComment = snapshot.activityComment ?? "";
    current.state.pending = current.runtime.pending;
    current.state.startingInputId =
      snapshot.taskActive && snapshot.phase !== "persistenceFailed"
        ? runtime.runs.find((run) => run.state === "running")?.id
        : undefined;
    const outgoing = current.state.outgoing;
    if (
      outgoing &&
      (snapshot.messageEntryIds?.includes(`input-${outgoing.id}`) ||
        runtime.runs.some((run) => run.id === outgoing.id))
    )
      current.state.outgoing = undefined;
    const entry = snapshot.replyEntryId;
    const messageIds = prefix?.messageIds ?? snapshot.messageEntryIds;
    const index = entry ? (messageIds?.indexOf(entry) ?? -1) : -1;
    const message = record.messages[index];
    current.state.replyTarget =
      entry && message?.role === "assistant"
        ? {
            entry,
            token: `reply:${offset + index}:${message.timestamp}:entry:${entry}`,
          }
        : undefined;
    current.state.transcript = [
      ...record.messages,
      ...(snapshot.partialMessage ? [snapshot.partialMessage] : []),
    ];
    current.state.messages = current.state.transcript.map(display);
    current.state.questions = retainedQuestions(current.runtime.events);
    const question = current.state.questions.at(-1);
    current.state.questionActionPending =
      question?.context !== undefined &&
      question.status === "answered" &&
      !current.runtime.events.some(
        (event) =>
          event.type === "question_action_completed" &&
          (event.data as { questionId?: string }).questionId === question.id,
      )
        ? question.id
        : undefined;
    const presented = current.state.questions.find(
      (question) =>
        !previousQuestions.some((previous) => previous.id === question.id),
    );
    if (presented && current.client.snapshot && !hydrating)
      current.state.questionAnnouncement = {
        id: presented.id,
        prompt: presented.prompt,
      };
    const previousNotices = current.state.pluginNotices ?? [];
    current.state.pluginNotices = pluginNotices(current.runtime.events);
    current.state.pluginNoticeAnnouncement = hydrating
      ? undefined
      : current.state.pluginNotices.find(
          (notice) =>
            !previousNotices.some((previous) => previous.id === notice.id),
        );
    current.state.contextUsage = () => ({
      used: estimatedContextTokens(snapshot),
      estimate: snapshot.contextEstimate,
    });
    const summaries = new Map<string, string | null>(prefix?.summaries);
    const checkpoint = runtime.checkpoint;
    for (const event of events)
      if (
        event.type === "context_compacted" &&
        event.runId !== checkpoint?.runId &&
        !summaries.has(event.runId)
      )
        summaries.set(event.runId, null);
    if (
      checkpoint &&
      snapshot.phase !== "persistenceFailed" &&
      checkpoint.summary.trim()
    )
      summaries.set(checkpoint.runId, checkpoint.summary);
    const active = snapshot.taskActive
      ? [...current.runtime.events]
          .reverse()
          .find(
            (event) =>
              event.type === "work_block_start" &&
              !current.runtime.events.some(
                (end) =>
                  end.type === "work_block_end" &&
                  end.runId === event.runId &&
                  (end.data as { workId?: string }).workId ===
                    (event.data as { workId?: string }).workId,
              ),
          )
      : undefined;
    const work = active?.data as
      (ActiveWorkBlock & { workId?: string }) | undefined;
    current.state.activeWork =
      work && Number.isFinite(work.startedAt)
        ? {
            id: work.workId ?? active!.id,
            summary: summaries.get(active!.runId),
            // Persisted starts use wall time; the live view uses a monotonic clock.
            startedAt:
              performance.now() - Math.max(0, Date.now() - work.startedAt),
            startMessageCount: work.startMessageCount,
          }
        : undefined;
    current.state.workBlocks = workBlocks(
      current.runtime.events.filter((event) => event !== active),
      record.messages.length,
      summaries,
    );
    const lastWork = current.state.workBlocks.at(-1);
    const modelFailed =
      snapshot.phase === "interrupted" &&
      snapshot.error &&
      !pendingQuestionAction() &&
      lastWork?.outcome === "error" &&
      lastWork.messageCount === record.messages.length;
    current.state.error =
      error === "native.ai.conversation.saveFailed"
        ? "ai.theConversationCouldNotBeSavedKeepThisWorkspace"
        : modelFailed
          ? (modelRequestError(snapshot.error) ??
            "ai.theResponseFailedCheckAIAccessReconnectIfYour")
          : (modelRequestError(error) ?? error);
    current.state.compactionPart = compactionPart(snapshot);
    current.state.toolActivity = current.runtime.events
      .filter((event) => event.type === "tool_intent")
      .map((event): ToolActivity => {
        const data = event.data as {
          name: string;
          args: unknown;
          toolCallId?: string;
          messageIndex?: number;
          pluginId?: string;
          pluginName?: string;
        };
        const id = data.toolCallId ?? event.id;
        const ended = current.runtime.events.find(
          (item) =>
            item.runId === event.runId &&
            item.sequence > event.sequence &&
            item.type === "tool_execution_end" &&
            (item.data as { toolCallId: string }).toolCallId === id,
        );
        const result = ended?.data as
          | {
              result?: ToolActivity["result"];
              isError?: boolean;
              durationMs?: number;
            }
          | undefined;
        const started = current.runtime.events.some(
          (item) =>
            item.type === "tool_execution_start" &&
            item.runId === event.runId &&
            (item.data as { toolCallId?: string }).toolCallId === id,
        );
        return {
          id,
          runId: event.runId,
          name: data.name,
          args: data.args,
          messageIndex: data.messageIndex,
          pluginId: data.pluginId,
          pluginName: data.pluginName,
          state: ended
            ? result?.isError
              ? "error"
              : "completed"
            : snapshot.taskActive
              ? started
                ? "running"
                : "intent"
              : "interrupted",
          result: result?.result,
          durationMs: result?.durationMs,
        };
      });
    if (!hydrating) {
      const questionId = pendingQuestion()?.id;
      const previous = owner.unread.replies.get(conversation);
      if (
        previous?.startsWith("question:") &&
        previous !== `question:${questionId}`
      )
        owner.unread.update(conversation);
      current.notify(snapshot, questionId);
      if (
        snapshot.replyEntryId &&
        !current.state.pending.some((input) => input.state === "pending")
      ) {
        void owner.unread.observe([
          {
            id: conversation,
            revision: record.revision,
            replyEntryId: snapshot.replyEntryId,
          },
        ]);
      }
    }
    if (replaceDraft) setInput(current.draftBase);
    current.state.hydrated = true;
    updateSummary(owner, record, current.creationAttempted);
  }
  async function load(): Promise<void> {
    if (current.state.ephemeral || !live()) return;
    if (current.loading) return current.loading;
    if (current.client.snapshot) return;
    current.loading = current.client.refresh();
    try {
      await current.loading;
    } catch (error) {
      if (live()) current.state.loadError = error;
      throw error;
    } finally {
      current.loading = undefined;
    }
  }
  function statusForDraft(): Promise<Status> {
    return invoke("ai_preview_conversation_status", {
      scope,
      model: current.draftModel?.model ?? null,
      connectionId: current.draftModel?.connectionId,
      thinking: current.draftThinking?.value ?? null,
      expected: current.draftThinking?.expected,
    });
  }
  function refresh(): Promise<void> {
    if (!live()) return Promise.resolve();
    if (current.state.selectingModel) {
      current.refreshAfterSelection = true;
      return Promise.resolve();
    }
    const task = refreshStatus().finally(() => {
      if (current.statusCompletion === task)
        current.statusCompletion = undefined;
    });
    current.statusCompletion = task;
    return task;
  }
  async function refreshStatus(): Promise<void> {
    const version = ++current.statusVersion;
    const results = await Promise.allSettled([
      (current.state.ephemeral
        ? statusForDraft()
        : getStatus(scope, conversation)
      ).then((status) => {
        if (!live() || version !== current.statusVersion) return;
        current.state.status = status;
        const connectionId = status.config?.connectionId;
        if (
          current.state.ephemeral &&
          connectionId &&
          !current.state.submitting &&
          !current.initialConversation
        ) {
          if (
            current.draftModel &&
            current.draftModel.connectionId !== connectionId
          )
            current.draftModel = undefined;
          const thinking = current.draftThinking?.expected;
          if (
            thinking &&
            (thinking.connectionId !== connectionId ||
              (status.selectedModel && thinking.model !== status.selectedModel))
          )
            current.draftThinking = undefined;
        }
        current.state.selectionUncertain = false;
        current.state.selectionError = "";
      }),
      load(),
      owner.unread.ready,
    ]);
    if (!live() || version !== current.statusVersion) return;
    if (results.some((result) => result.status === "rejected")) {
      current.state.status = null;
      current.state.error = "ai.aiAccessOrConversationHistoryCouldNotBeRead";
    } else if (
      current.state.error ===
        "ai.aiAccessOrConversationHistoryCouldNotBeRead" ||
      (current.state.error === "ai.modelChoicesCouldNotBeRead" &&
        !aiSettings().state.error)
    ) {
      if (current.actionError === current.state.error)
        current.actionError = undefined;
      current.state.error = "";
    }
  }
  async function selectPreference(
    kind: "model" | "thinking",
    value: string | null,
    expected?: ConversationModel,
  ): Promise<boolean> {
    if (current.state.selectingModel || !live()) return false;
    current.state.selectingModel = true;
    current.state.selectionError = "";
    ++current.statusVersion;
    try {
      let status: Status;
      if (current.state.ephemeral) {
        status = await statusForDraft();
        if (
          expected &&
          (expected.connectionId !== status.config?.connectionId ||
            (kind === "thinking" && status.selectedModel !== expected.model))
        )
          throw "native.ai.model.selectionChanged";
      } else if (kind === "model") {
        if (value !== null && !expected)
          throw "native.ai.model.selectionChanged";
        status = await selectConversationModel(
          scope,
          conversation,
          expected ?? null,
        );
      } else {
        if (!expected) throw "native.ai.model.selectionChanged";
        status = await selectConversationThinking(
          scope,
          conversation,
          value,
          expected,
        );
      }
      if (!live()) return false;
      current.state.status = status;
      current.state.selectionUncertain = false;
      if (!current.state.ephemeral && !status.modelError) {
        if (kind === "model") current.draftModel = undefined;
        else current.draftThinking = undefined;
      }
      return !status.modelError;
    } catch (reason) {
      if (!live()) return false;
      if (reason === "native.ai.model.selectionChanged") {
        if (kind === "model") current.draftModel = undefined;
        current.draftThinking = undefined;
      }
      current.state.selectionError =
        "ai.theChatModelCouldNotBeChangedFinishAny";
      current.state.selectionUncertain = true;
      try {
        const status = await (current.state.ephemeral
          ? statusForDraft()
          : getStatus(scope, conversation));
        if (live()) {
          current.state.status = status;
          current.state.selectionUncertain = false;
        }
      } catch {
        /* A failed write can have committed; only readback or retry can settle it. */
      }
      return false;
    } finally {
      current.state.selectingModel = false;
      if (current.refreshAfterSelection) {
        current.refreshAfterSelection = false;
        await refresh();
      }
    }
  }
  function select(
    kind: "model" | "thinking",
    value: string | null,
  ): Promise<boolean> {
    if (current.state.selectingModel) return Promise.resolve(false);
    const connectionId = current.state.status?.config?.connectionId;
    const model =
      kind === "model" ? value : current.state.status?.selectedModel;
    const expected =
      connectionId && model ? { connectionId, model } : undefined;
    if (current.state.ephemeral || current.initialConversation) {
      if (kind === "model") current.draftModel = expected;
      current.draftThinking =
        kind === "thinking" && value && expected
          ? { value, expected }
          : undefined;
    }
    current.selectionCompletion = selectPreference(kind, value, expected);
    return current.selectionCompletion;
  }

  async function writeDraft(
    expected: ConversationInput,
    value: ConversationInput,
  ) {
    const changedDuringEdit = !sameInput(expected, current.draftBase);
    const preserveExpected =
      changedDuringEdit &&
      !!(
        expected.text ||
        expected.attachments.length ||
        expected.references.length
      );
    const retain =
      current.retainInitialDraft || (changedDuringEdit && !preserveExpected);
    current.writingDraft = { input: value, version: current.draftVersion };
    try {
      await current.client.action({
        version: 1,
        type: "draft",
        expected,
        input: value,
        ...(preserveExpected ? { preserveExpected: true } : {}),
        ...(retain ? { retain: true } : {}),
      });
      current.retainInitialDraft = false;
    } finally {
      if (!current.client.hasUncertainAction) current.writingDraft = undefined;
    }
  }
  async function saveDraft(): Promise<void> {
    clearTimeout(current.draftTimer);
    const save = current.draftWrites.then(async () => {
      if (!live() || current.state.ephemeral || current.optimisticSubmit)
        return;
      if (!sameInput(input(), nativeDraft(current))) await load();
      if (current.client.hasUncertainAction || current.state.unsaved)
        throw new Error("ai.saveTheConversationBeforeClosing");
      current.actionError = undefined;
      while (live() && !current.optimisticSubmit) {
        const value = input();
        const expected = nativeDraft(current);
        if (sameInput(value, expected)) return;
        const version = current.draftVersion;
        await writeDraft(expected, value);
        if (!current.optimisticSubmit && version === current.draftVersion)
          setInput(nativeDraft(current));
      }
    });
    current.draftWrites = save.catch(() => {});
    return save;
  }
  function scheduleDraftSave() {
    clearTimeout(current.draftTimer);
    if (
      current.state.ephemeral ||
      current.state.unsaved ||
      current.state.submitting
    )
      return;
    current.draftTimer = setTimeout(() => {
      void saveDraft().catch((error) => {
        if (live()) {
          current.state.unsaved = true;
          current.state.error = error;
        }
      });
    }, 300);
  }
  if (!current.stopWatching) {
    const effects = effectScope(true);
    effects.run(() =>
      watch(
        () => [
          current.state.draft,
          JSON.stringify(current.state.draftAttachments),
          JSON.stringify(current.state.draftReferences),
        ],
        () => {
          if (current.restoringDraft || !live()) return;
          current.draftVersion++;
          scheduleDraftSave();
        },
        { flush: "sync" },
      ),
    );
    current.stopWatching = () => effects.stop();
  }
  async function startConversation(
    input?: ConversationInput,
    canStart = live,
    initialTitle?: string,
    submitting = false,
  ): Promise<void> {
    if (!current.state.ephemeral && !current.initialConversation) return;
    try {
      current.initialInput ??= input;
      input = current.initialInput;
      await current.attachmentWrites;
      if (!canStart()) {
        if (!current.creationAttempted) current.initialInput = undefined;
        return;
      }
      const development =
        current.state.development ?? current.ephemeralDevelopment;
      current.initialConversation ??= {
        title:
          current.draftTitle ??
          initialTitle ??
          provisionalTitle(input?.text ?? current.state.draft),
        draft: input?.text ?? current.state.draft,
        ...(development ? { development } : {}),
        ...(development && !current.state.development
          ? { developmentPaused: true }
          : {}),
        runtime: {
          ...emptyRuntime(),
          draftAttachments: [
            ...(input?.attachments ?? current.state.draftAttachments),
          ],
          ...(input?.references?.length || current.state.draftReferences.length
            ? {
                draftReferences: [
                  ...(input?.references ?? current.state.draftReferences),
                ],
              }
            : {}),
        },
      };
      const { developmentPaused, ...initial } = current.initialConversation;
      if (!current.record) {
        let stored: ConversationRecord | undefined;
        if (current.creationAttempted) {
          const list = readConversationList(
            await invoke("ai_conversations", { scope }),
          );
          if (list.some((item) => item.id === conversation))
            stored = readConversationRecord(
              await invoke("ai_conversation_read", { scope, conversation }),
              conversation,
            );
        }
        if (!stored) {
          current.creationAttempted = true;
          try {
            stored = readConversationRecord(
              await invoke("ai_create_conversation", {
                scope,
                id: conversation,
                title: initial.title,
                initial: {
                  draft: initial.draft,
                  ...(current.recoveredDraft ? { recoveredDraft: true } : {}),
                  attachments: initial.runtime?.draftAttachments ?? [],
                  references: initial.runtime?.draftReferences ?? [],
                  ...(initial.development
                    ? { development: initial.development }
                    : {}),
                  ...(developmentPaused ? { developmentPaused } : {}),
                },
              }),
              conversation,
            );
          } catch (error) {
            if (error === "native.ai.conversation.tooLargeToSave") {
              // Size validation precedes creation, so a retry can use the edited input.
              current.creationAttempted = undefined;
              if (submitting && input && canStart()) {
                // A message can fit in history even when it cannot fit in metadata.
                current.retainInitialDraft = true;
                current.initialConversation = {
                  ...current.initialConversation,
                  draft: "",
                  runtime: emptyRuntime(),
                };
                return startConversation(input, canStart, initialTitle);
              }
              current.initialInput = undefined;
              current.initialConversation = undefined;
              throw error;
            }
            try {
              stored = readConversationRecord(
                await invoke("ai_conversation_read", { scope, conversation }),
                conversation,
              );
            } catch {
              throw error;
            }
          }
        }
        if (
          !sameContent(stored, { ...stored, ...initial, messages: [] }) ||
          canonicalMessages(stored.development) !==
            canonicalMessages(initial.development)
        )
          throw new Error("native.ai.conversation.conflict");
        if (!live()) return;
        current.record = stored;
        current.state.title = stored.title;
        current.state.ephemeral = false;
        current.revealRecovery = undefined;
        updateSummary(owner, stored, true);
      }
      if (current.draftModel != null) {
        if (
          !(await selectPreference(
            "model",
            current.draftModel.model,
            current.draftModel,
          ))
        )
          throw new Error("ai.theChatModelCouldNotBeChangedFinishAny");
      }
      if (current.draftThinking != null) {
        const { value, expected } = current.draftThinking;
        if (!(await selectPreference("thinking", value, expected)))
          throw new Error("ai.theChatModelCouldNotBeChangedFinishAny");
      }
      if (current.draftTitle !== undefined) {
        await load();
        await current.client.action({
          version: 1,
          type: "renameTitle",
          expected: current.record!.title,
          title: current.draftTitle,
        });
        current.draftTitle = undefined;
      }
      current.initialConversation = undefined;
      current.ephemeralDevelopment = undefined;
      current.initialInput = undefined;
      current.creationAttempted = undefined;
    } catch (error) {
      if (live()) {
        current.state.unsaved = true;
        current.state.error =
          "ai.theConversationCouldNotBeSavedKeepThisWorkspace";
      }
      throw error;
    }
  }

  async function action(value: ConversationAction): Promise<void> {
    current.actionError = undefined;
    await load();
    if (!live()) throw new Error("plugins.workspaceUnavailable");
    await current.client.action(value);
  }
  function runId(): string | undefined {
    return (
      (current.client.snapshot?.questionBusy
        ? (current.client.snapshot.actionId ?? undefined)
        : undefined) ??
      current.runtime.runs.find((run) => run.state === "running")?.id ??
      current.submissionId
    );
  }
  const abort = (): void => {
    current.preparation?.abort();
    const id = runId();
    if (id)
      void current.client
        .action({ version: 1, type: "cancel", runId: id })
        .catch((error) => {
          if (live()) current.state.error = error;
        });
  };
  function aiSettings() {
    return workspaceAiSettings(
      scope,
      current.state.status?.config?.connectionId,
    );
  }
  async function waitForAccess(signal: AbortSignal): Promise<void> {
    let cancel!: () => void;
    const stopped = new Promise<void>((resolve) => {
      cancel = resolve;
    });
    signal.addEventListener("abort", cancel, { once: true });
    try {
      const resolvingStatus = !current.state.status && current.statusCompletion;
      if (resolvingStatus) {
        let pending: Promise<void> | undefined = resolvingStatus;
        while (pending) {
          await Promise.race([pending, stopped]);
          if (signal.aborted || !live()) return;
          pending = current.statusCompletion;
        }
        const status = current.state.status;
        if (!status) throw "ai.aiAccessOrConversationHistoryCouldNotBeRead";
        if (!status.available)
          throw new Error(status.reason ?? "native.ai.access.required");
        if (!status.selectedModel || status.modelError)
          throw new Error(
            status.modelError ?? "native.ai.prompt.modelUnavailable",
          );
      }
      let settings = aiSettings();
      while (settings.loadCompletion) {
        await Promise.race([settings.loadCompletion, stopped]);
        if (signal.aborted || !live()) return;
        settings = aiSettings();
      }
      if (settings.state.error || settings.state.saving)
        throw "ai.modelChoicesCouldNotBeRead";
    } finally {
      signal.removeEventListener("abort", cancel);
    }
  }
  async function submit(kind?: PendingKind): Promise<void> {
    const version = current.draftVersion;
    const preparation = new AbortController();
    current.preparation = preparation;
    const captured = input();
    const actionId = crypto.randomUUID();
    const timestamp = Date.now();
    if (!kind) {
      current.optimisticSubmit = true;
      current.state.outgoing = {
        id: actionId,
        message: {
          role: "user",
          content: [
            captured.text,
            ...captured.attachments.map(({ name }) => name),
            ...captured.references.map(({ path }) => path),
          ]
            .filter(Boolean)
            .join("\n"),
          timestamp,
        },
      };
      setInput(recordInput());
    }
    let accepted = false;
    try {
      await waitForAccess(preparation.signal);
      await current.attachmentWrites;
      if (preparation.signal.aborted || !live()) return;
      if (current.state.ephemeral || current.initialConversation)
        await startConversation(
          captured,
          () => live() && !preparation.signal.aborted,
          undefined,
          true,
        );
      if (preparation.signal.aborted || !live()) return;
      await load();
      if (kind) await saveDraft();
      else {
        await current.draftWrites;
        if (preparation.signal.aborted || !live()) return;
        if (current.state.unsaved || current.client.hasUncertainAction)
          throw new Error("ai.saveTheConversationBeforeClosing");
        const expected = nativeDraft(current);
        if (!sameInput(captured, expected))
          await writeDraft(expected, captured);
      }
      if (preparation.signal.aborted || !live()) return;
      if (kind) {
        current.submissionInput = captured;
        current.submissionVersion = version;
      }
      current.submissionId = actionId;
      await current.client.action(
        kind
          ? { version: 1, type: "enqueue", kind, input: captured, timestamp }
          : { version: 1, type: "submit", input: captured, timestamp },
        actionId,
      );
      accepted = true;
    } catch (error) {
      if (live()) {
        current.actionError = error;
        current.state.error = error;
        current.state.unsaved =
          current.state.unsaved || current.client.hasUncertainAction;
      }
    } finally {
      if (
        !kind &&
        !accepted &&
        live() &&
        current.state.outgoing?.id === actionId &&
        !(current.submissionId && current.client.hasUncertainAction)
      ) {
        const draft = input();
        setInput({
          text: [captured.text, draft.text].filter(Boolean).join("\n\n"),
          attachments: [
            ...new Map(
              [...captured.attachments, ...draft.attachments].map((item) => [
                item.id,
                item,
              ]),
            ).values(),
          ],
          references: mergeReferences([
            ...captured.references,
            ...draft.references,
          ]),
        });
        current.state.outgoing = undefined;
      }
      current.optimisticSubmit = undefined;
      current.preparation = undefined;
      current.state.submitting = false;
      current.submissionId = undefined;
      current.submissionInput = undefined;
      if (current.client.snapshot) project(current.client.snapshot);
      else current.state.running = false;
      if (
        accepted &&
        !kind &&
        live() &&
        !sameInput(input(), nativeDraft(current))
      )
        scheduleDraftSave();
    }
    if (accepted && !kind) {
      try {
        await current.client.settled();
      } catch (error) {
        if (live()) {
          current.actionError = error;
          current.state.error = error;
        }
      }
    }
  }
  function blocked(): boolean {
    return (
      !live() ||
      current.state.questionBusy ||
      !!pendingQuestion() ||
      !!pendingQuestionAction() ||
      current.state.selectingModel ||
      current.state.selectionUncertain ||
      current.state.unsaved ||
      ownsDictation(scope, conversation)
    );
  }
  function attachFiles(
    select: () => Promise<FileSelection>,
    queue = false,
  ): Promise<void> {
    if (!queue && current.state.attachmentBusy) return current.attachmentWrites;
    current.state.attachmentBusy = true;
    const task = current.attachmentWrites.then(async () => {
      try {
        await load();
        if (!live()) return;
        const selection = await select();
        if (!live()) return;
        if (
          !selection.references.length &&
          !selection.attachments.length &&
          !selection.failed
        )
          return;
        const references = mergeReferences([
          ...current.state.draftReferences,
          ...selection.references,
        ]);
        const overLimit = references.length > 32;
        if (!overLimit) current.state.draftReferences = references;
        current.state.draftAttachments = [
          ...current.state.draftAttachments,
          ...selection.attachments,
        ];
        await saveDraft();
        if (live() && (selection.failed || overLimit))
          current.state.error = overLimit
            ? "references.tooMany"
            : "chat.attachmentFailed";
      } catch (error) {
        if (live())
          current.state.error =
            typeof error === "string" && error.startsWith("native.")
              ? error
              : "chat.attachmentFailed";
      }
    });
    current.attachmentWrites = task;
    void task.finally(() => {
      if (current.attachmentWrites === task)
        current.state.attachmentBusy = false;
    });
    return task;
  }
  if (initialRecord && !current.record) {
    current.record = readConversationRecord(initialRecord, conversation);
    current.runtime = current.record.runtime ?? emptyRuntime();
    current.draftBase = recordInput(current.record);
    if (!current.draftVersion) setInput(current.draftBase);
    current.state.title = current.record.title;
    current.state.transcript = [...current.record.messages];
    current.state.messages = current.state.transcript.map(display);
  }
  return {
    state: current.state,
    get unreadReply() {
      if (!current.state.hydrated) return undefined;
      const token = owner.unread.replies.get(conversation);
      if (!token?.startsWith("entry:")) return token;
      const target = current.state.replyTarget;
      return target?.entry === token.slice(6) ? target.token : undefined;
    },
    markRead(token: string) {
      if (!live() || this.unreadReply !== token) return;
      owner.unread.markRead(
        conversation,
        owner.unread.replies.get(conversation)!,
      );
    },
    async loadOlder(): Promise<void> {
      const snapshot = current.client.snapshot;
      const before = current.state.historyBefore;
      if (!snapshot || !before || current.state.historyLoading) return;
      current.state.historyLoading = true;
      try {
        const page = await current.client.history(before);
        if (!live() || current.client.snapshot !== snapshot) return;
        if (page.metadata.selectedEntryId !== snapshot.selectedEntryId) return;
        const older = historyWithIds(page.entries);
        const existing = current.historyPrefix;
        const source = existing?.record ?? snapshot.record;
        current.historyPrefix = {
          messageIds: [...older.messageIds, ...(existing?.messageIds ?? [])],
          summaries: new Map([
            ...older.summaries,
            ...(existing?.summaries ?? []),
          ]),
          offset: page.messageOffset,
          tip: page.metadata.selectedEntryId!,
          before: page.nextBefore,
          record: {
            ...source,
            messages: [...older.messages, ...source.messages],
            runtime: {
              ...(source.runtime ?? emptyRuntime()),
              events: [...older.events, ...(source.runtime?.events ?? [])],
            },
          },
        };
        projectRecord(snapshot, true);
      } catch (error) {
        if (live()) current.state.error = error;
      } finally {
        if (live()) current.state.historyLoading = false;
      }
    },
    refreshAccess: refresh,
    async reconcileCatalog() {
      await current.statusCompletion;
      if (current.state.status?.catalog?.source === "unknown") await refresh();
    },
    refresh: async () => {
      if (!current.state.ephemeral && current.client.snapshot)
        await current.client.refresh();
      await refresh();
    },
    saveDraft,
    deleteConversation(): Promise<void> {
      if (current.deletion) return current.deletion;
      if (current.disposed) return Promise.resolve();
      current.preparation?.abort();
      clearTimeout(current.draftTimer);
      const deletion = (async () => {
        await Promise.allSettled([
          current.draftWrites,
          current.attachmentWrites,
          current.selectionCompletion,
          owner.archiveChanges.get(conversation)?.writing,
        ]);
        await invoke("ai_conversation_delete", { scope, conversation });
        owner.archiveChanges.delete(conversation);
        current.disposed = true;
        current.client.dispose();
        current.stopWatching?.();
        owner.sessions.delete(conversation);
        owner.state.deletedConversationIds.add(conversation);
        owner.unread.forget(conversation);
        owner.state.conversations = owner.state.conversations.filter(
          (item) => item.id !== conversation,
        );
      })()
        .catch(async (error) => {
          await current.client.refresh().catch(() => {});
          throw error;
        })
        .finally(() => {
          current.deletion = undefined;
          if (current.client.snapshot) project(current.client.snapshot);
        });
      current.deletion = deletion;
      return deletion;
    },
    async resumeResponse(runId: string): Promise<void> {
      await action({ version: 1, type: "resumeResponse", runId });
    },
    persistRecoveredDraft(reveal?: (id: string) => void): void {
      // Keep navigation and close from discarding the only remaining input.
      // An unsent draft must not supply a conversation title.
      current.state.unsaved = true;
      current.recoveredDraft = true;
      current.draftWrites = startConversation(input(), live, "").then(
        () => {
          current.draftBase = recordInput(current.record);
          current.state.unsaved = false;
          if (!sameInput(input(), current.draftBase)) scheduleDraftSave();
        },
        () => {
          if (live() && current.state.ephemeral && reveal) {
            current.revealRecovery = () => reveal(conversation);
            current.revealRecovery();
          }
        },
      );
    },
    async persistPreparedAssignment(canStart: () => boolean): Promise<void> {
      if (!live() || !canStart())
        throw new Error("plugins.workspaceUnavailable");
      await startConversation(undefined, () => live() && canStart());
      if (!live() || !canStart())
        throw new Error("plugins.workspaceUnavailable");
      await load();
      current.state.unsaved =
        current.client.hasUncertainAction ||
        current.client.snapshot?.phase === "persistenceFailed";
      await saveDraft();
    },
    // Resolve on native acceptance, not at the end of the model's work.
    submitPreparedAssignment(canStart: () => boolean): Promise<boolean> {
      if (current.preparedSubmitted) return Promise.resolve(true);
      if (current.preparedSubmitting) return current.preparedSubmitting;
      const task = (async () => {
        if (!live() || !canStart() || current.state.submitting) return false;
        current.state.submitting = true;
        current.state.running = true;
        try {
          if (!current.preparedSubmission) {
            if (
              blocked() ||
              current.state.ephemeral ||
              !current.state.draft.trim()
            )
              return false;
            await saveDraft();
            if (!live() || !canStart()) return false;
            current.preparedSubmission = {
              id: crypto.randomUUID(),
              generation: current.client.snapshot?.generation,
              action: {
                version: 1,
                type: "submit",
                input: input(),
                timestamp: Date.now(),
              },
            };
          }
          const submission = current.preparedSubmission;
          if (current.client.snapshot?.phase === "persistenceFailed")
            await current.client.action({
              version: 1,
              type: "retryPersistence",
            });
          if (!live() || !canStart()) return false;
          const snapshot = await current.client.action(
            submission.action,
            submission.id,
            submission.generation,
          );
          if (snapshot.phase === "persistenceFailed") return false;
          current.preparedSubmitted = true;
          return true;
        } finally {
          current.state.submitting = false;
          if (current.client.snapshot) project(current.client.snapshot);
        }
      })();
      current.preparedSubmitting = task;
      current.inputCompletion = task.then(
        () => {},
        () => {},
      );
      void task
        .finally(() => {
          current.preparedSubmitting = undefined;
        })
        .catch(() => {});
      return task;
    },
    async presentQuestion(value: ConversationQuestion) {
      if (
        current.state.running ||
        current.state.questionBusy ||
        current.state.unsaved
      )
        throw new Error("chatQuestion.busy");
      await action({
        version: 1,
        type: "presentQuestion",
        question: readQuestion(value),
      });
    },
    async supersedeQuestion(questionId: string) {
      await action({ version: 1, type: "supersedeQuestion", questionId });
    },
    answerQuestion(response: QuestionResponse): Promise<void> {
      if (
        current.state.questionBusy ||
        current.state.running ||
        current.state.unsaved ||
        current.state.attachmentBusy ||
        ownsDictation(scope, conversation)
      )
        return Promise.reject(new Error("chatQuestion.busy"));
      validateAnswer(
        pendingQuestion(),
        response,
        !!current.state.draftAttachments.length ||
          !!current.state.draftReferences.length,
      );
      const captured =
        response.choiceId === undefined
          ? { ...input(), text: response.text }
          : { text: "", attachments: [], references: [] };
      current.questionSubmitting = true;
      current.state.questionBusy = true;
      const version = current.draftVersion;
      const preparation = new AbortController();
      current.preparation = preparation;
      const task = (async () => {
        try {
          await saveDraft();
          await load();
          if (preparation.signal.aborted || !live()) return;
          current.submissionInput =
            response.choiceId === undefined ? captured : undefined;
          current.submissionVersion = version;
          current.submissionId = crypto.randomUUID();
          await current.client.action(
            {
              version: 1,
              type: "answerQuestion",
              response,
              input: captured,
              timestamp: Date.now(),
            },
            current.submissionId,
          );
        } finally {
          current.preparation = undefined;
          current.questionSubmitting = false;
          current.submissionId = undefined;
          current.submissionInput = undefined;
          if (current.client.snapshot) project(current.client.snapshot);
          else current.state.questionBusy = false;
        }
        await current.client.settled();
      })();
      current.completion = task;
      return task;
    },
    retryQuestionAction(questionId: string): Promise<void> {
      if (
        current.state.questionBusy ||
        current.state.running ||
        current.state.unsaved
      )
        return Promise.reject(new Error("chatQuestion.busy"));
      current.questionSubmitting = true;
      current.state.questionBusy = true;
      const preparation = new AbortController();
      current.preparation = preparation;
      const task = (async () => {
        try {
          await load();
          if (preparation.signal.aborted || !live()) return;
          current.submissionId = crypto.randomUUID();
          await current.client.action(
            { version: 1, type: "retryQuestionAction", questionId },
            current.submissionId,
          );
        } finally {
          current.preparation = undefined;
          current.submissionId = undefined;
          current.questionSubmitting = false;
          if (current.client.snapshot) project(current.client.snapshot);
          else current.state.questionBusy = false;
        }
        await current.client.settled();
      })();
      current.completion = task;
      return task;
    },
    async renameTitle(value: string) {
      const title = value.trim();
      if (!title || Array.from(title).length > 256)
        throw new Error("chat.titleInvalid");
      if (current.state.ephemeral) {
        current.draftTitle = title;
        current.state.title = title;
        return;
      }
      current.draftTitle = undefined;
      await load();
      await action({
        version: 1,
        type: "renameTitle",
        expected: current.record!.title,
        title,
      });
    },
    async dictate() {
      await load();
      if (!live()) return;
      const { dictateDraft } = await import("../dictation/draft");
      if (live())
        await dictateDraft(scope, conversation, current.state, live, saveDraft);
    },
    async notifyPluginAvailable(
      plugin: { pluginId: string; pluginName: string },
      _runId?: string,
    ) {
      await action({
        version: 1,
        type: "notifyPluginAvailable",
        pluginId: plugin.pluginId,
      });
    },
    selectModel: (model: string | null) => select("model", model),
    selectThinking: (thinking: string | null) => select("thinking", thinking),
    inheritModel: () => select("model", null),
    async recallPending() {
      if (current.state.submitting || current.state.recalling) return;
      current.state.recalling = true;
      try {
        await saveDraft();
        await action({ version: 1, type: "recall" });
      } finally {
        current.state.recalling = false;
      }
    },
    async addReference(reference: ContentReference) {
      if (
        !validReference(reference) ||
        reference.workspaceId !== scope ||
        current.state.draftReferences.length >= 32
      )
        throw new Error("native.content.reference.invalid");
      await load();
      if (!live()) return;
      current.state.draftReferences = mergeReferences([
        ...current.state.draftReferences,
        { ...reference },
      ]);
      await saveDraft();
    },
    async removeReference(reference: ContentReference) {
      await load();
      current.state.draftReferences = current.state.draftReferences.filter(
        (item) => referenceKey(item) !== referenceKey(reference),
      );
      await saveDraft();
    },
    pickAttachments: () =>
      attachFiles(() => invoke<FileSelection>("ai_attachment_pick", { scope })),
    attachDroppedFiles: (dropId: string) =>
      attachFiles(() =>
        invoke<FileSelection>("ai_attachment_drop", { scope, dropId }),
      ),
    attachPastedImages: (images: File[]) =>
      attachFiles(() => storePastedImages(scope, images), true),
    removeAttachment(id: string) {
      current.state.draftAttachments = current.state.draftAttachments.filter(
        (item) => item.id !== id,
      );
    },
    async setDevelopmentMode(enabled: boolean) {
      const state = current.state;
      if (
        !live() ||
        state.loadError ||
        state.unsaved ||
        (!new RegExp(developmentUuidPattern).test(conversation) &&
          (enabled || !state.development))
      )
        throw new Error("pluginDevelopment.modeUnavailable");
      if (
        state.running ||
        state.questionBusy ||
        state.submitting ||
        state.switchingMode
      )
        throw new Error("pluginDevelopment.modeBusy");
      state.switchingMode = true;
      try {
        if (state.ephemeral && !current.initialConversation) {
          current.ephemeralDevelopment ??= state.development;
          state.development = enabled
            ? (current.ephemeralDevelopment ?? Object.freeze({ version: 2 }))
            : undefined;
        } else {
          await action({ version: 1, type: "setDevelopmentMode", enabled });
        }
      } finally {
        state.switchingMode = false;
      }
    },
    send(kind: PendingKind = "steering"): Promise<void> {
      const settings = aiSettings().state;
      if (
        blocked() ||
        current.state.switchingMode ||
        current.state.recalling ||
        settings.saving ||
        settings.error ||
        (current.state.ephemeral && current.state.attachmentBusy) ||
        (!current.state.draft.trim() &&
          !current.state.draftAttachments.length &&
          !current.state.draftReferences.length)
      )
        return Promise.resolve();
      if (current.state.submitting)
        return current.completion ?? Promise.resolve();
      const queued = current.state.running;
      current.state.submitting = true;
      current.state.running = true;
      clearTimeout(current.draftTimer);
      const task = submit(queued ? kind : undefined);
      current.inputCompletion = task;
      if (!queued) current.completion = task;
      return task;
    },
    abort,
    async retrySave() {
      await current.attachmentWrites;
      await current.draftWrites;
      if (current.state.ephemeral || current.initialConversation) {
        await startConversation(undefined, live, "");
        current.state.unsaved = false;
        current.state.error = "";
      }
      await load();
      current.actionError = undefined;
      if (
        current.client.hasUncertainAction ||
        current.client.snapshot?.phase === "persistenceFailed"
      )
        await current.client.retry();
      if (current.client.snapshot) project(current.client.snapshot);
      current.writingDraft = undefined;
      await saveDraft();
    },
    async abortAndWait() {
      abort();
      await current.completion;
      await current.inputCompletion;
      if (current.client.snapshot) await current.client.settled();
      await current.attachmentWrites;
      await current.selectionCompletion;
      if (current.state.unsaved)
        throw new Error("ai.saveTheConversationBeforeClosing");
      await saveDraft();
    },
  };
}
function sameContent(
  left: ConversationRecord,
  right: ConversationRecord,
): boolean {
  return (
    canonicalMessages({
      ...left,
      revision: 0,
      runtime: left.runtime ?? emptyRuntime(),
    }) ===
    canonicalMessages({
      ...right,
      revision: 0,
      runtime: right.runtime ?? emptyRuntime(),
    })
  );
}
function canonicalMessages(value: unknown): string {
  return JSON.stringify(value, (_key, item: unknown) =>
    item && typeof item === "object" && !Array.isArray(item)
      ? Object.fromEntries(
          Object.entries(item).sort(([left], [right]) =>
            left.localeCompare(right),
          ),
        )
      : item,
  );
}
export function workspaceChatConnections(scope: string) {
  return workspace(scope).connectionInventory;
}
export async function refreshWorkspaceChats(scope: string): Promise<void> {
  const owner = workspaces.get(scope);
  if (!owner) return;
  await Promise.all([
    owner.connectionInventory.refreshIfChecked(),
    ...[...owner.sessions.keys()].map((id) =>
      workspaceChat(scope, id).refreshAccess(),
    ),
  ]);
}
export function workspaceChatActivity(scope: string): {
  running: boolean;
  selectingModel: boolean;
} {
  const owner = workspace(scope);
  return {
    running: [...owner.sessions.values()].some(
      (session) => session.state.running || session.state.questionBusy,
    ),
    selectingModel: [...owner.sessions.values()].some(
      (session) => session.state.selectingModel,
    ),
  };
}
export async function saveChatDrafts(scope?: string): Promise<void> {
  for (const [id, owner] of workspaces)
    if (!scope || scope === id) {
      await Promise.allSettled(
        [...owner.archiveChanges.values()].map((change) => change.writing),
      );
      for (const [conversation, session] of owner.sessions) {
        if (session.state.questionBusy && session.completion)
          await session.completion;
        if (session.state.running || session.state.questionBusy)
          throw new Error("ai.saveTheConversationBeforeClosing");
        await session.attachmentWrites;
        await session.selectionCompletion;
        if (session.state.unsaved) session.revealRecovery?.();
        await workspaceChat(id, conversation).saveDraft();
        if (session.client.snapshot?.draftTooLarge)
          throw new Error("native.ai.conversation.tooLargeToSave");
        if (
          session.state.running ||
          session.state.questionBusy ||
          session.state.unsaved
        )
          throw new Error("ai.saveTheConversationBeforeClosing");
      }
    }
  for (const [id, owner] of workspaces)
    if (!scope || scope === id)
      for (const session of owner.sessions.values()) {
        const local = {
          text: session.state.draft,
          attachments: session.state.draftAttachments,
          references: session.state.draftReferences,
        };
        if (
          session.state.running ||
          session.state.questionBusy ||
          session.state.selectingModel ||
          session.state.unsaved ||
          session.client.snapshot?.draftTooLarge ||
          (!session.state.ephemeral && !sameInput(local, nativeDraft(session)))
        )
          throw new Error("ai.saveTheConversationBeforeClosing");
      }
}
export async function abortWorkspaceChats(scope: string): Promise<void> {
  await invoke("ai_conversations_abort", { scope });
}
export function discardUnsentChat(
  scope: string,
  conversation: string,
): boolean {
  const owner = workspaces.get(scope);
  const session = owner?.sessions.get(conversation);
  if (
    !session?.state.ephemeral ||
    session.state.running ||
    session.state.unsaved
  )
    return false;
  session.disposed = true;
  session.client.dispose();
  clearTimeout(session.draftTimer);
  session.stopWatching?.();
  owner!.sessions.delete(conversation);
  return true;
}
export function closeChats(open: string[]): void {
  for (const [scope, owner] of workspaces)
    if (!open.includes(scope)) {
      owner.listVersion++;
      for (const session of owner.sessions.values()) {
        session.disposed = true;
        session.preparation?.abort();
        session.client.dispose();
        clearTimeout(session.draftTimer);
        session.stopWatching?.();
      }
      workspaces.delete(scope);
    }
}
