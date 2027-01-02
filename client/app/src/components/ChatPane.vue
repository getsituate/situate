<script setup lang="ts">
import { t, localizeError } from "@situate/localization";
import {
  computed,
  defineAsyncComponent,
  inject,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  shallowRef,
  useId,
  useTemplateRef,
  watch,
  watchPostEffect,
} from "vue";
import { workspaceChat, workspaceChatConnections } from "../ai/chat";
import { modelRequestError } from "../ai/request-errors";
import type { ActionIssue } from "../ai/chat-recovery";
import { isRetiredSetupQuestion } from "../onboarding/questions";
import FirstSteps from "../onboarding/FirstSteps.vue";
import {
  firstDayState,
  dismissFirstStep,
  firstDayHasTasks,
  recommendedFirstSteps,
  remainingFirstSteps,
  setFirstStepsVisible,
  startFirstStepKey,
  type FirstStepChoice,
} from "../onboarding/first-day";
import ErrorDialog from "../errors/ErrorDialog.vue";
import {
  referenceKey,
  mergeReferences,
  type ContentReference,
} from "../files/content-reference";
import { filesRequest } from "../files/api";
import { workspaceSession } from "../files/sessions";
import { resolveReference } from "../files/reference-operations";
import {
  workspaceContextTarget,
  workspaceDocumentKind,
  workspaceReferenceLabel,
} from "../settings/workspace-context";
import type { PresentationValue, ViewTarget } from "../layout/navigation";
import { showChat } from "../sounds/runtime";
import { paneVisibility } from "../layout/pane-visibility";
import { openInNewTabKey } from "../layout/tab-navigation";
import {
  SituateButton,
  SituateIcon,
  SituateIconButton,
  SituateDialog,
  SituateLoading,
  type ShortcutHint,
} from "@situate/ui";
import SituateErrorScreen from "./SituateErrorScreen.vue";
import GuideLink from "../user-guide/GuideLink.vue";
import ChatGreeting from "./chat/ChatGreeting.vue";
import ChatAccessWelcome from "./chat/ChatAccessWelcome.vue";
import { chooseGreeting } from "./chat/greetings";
import { useChatScroll } from "./chat/use-chat-scroll";
import QuestionPrompt from "./chat/QuestionPrompt.vue";
import ChatSystemAnnouncement from "./chat/ChatSystemAnnouncement.vue";
import ChatMarkdown from "./chat/ChatMarkdown.vue";
import type { ConversationQuestion, QuestionResponse } from "../ai/question";
import ChatComposer from "./ChatComposer.vue";
import ChatAttachmentPreview from "./chat/ChatAttachmentPreview.vue";
import { mayHaveImagePreview } from "../ai/attachment-runtime";
import ChatModelPicker from "../ai/ChatModelPicker.vue";
import { workspaceAiSettings } from "../ai/settings";
import { useCatalogRefresh } from "../ai/useCatalogRefresh";
import ChatTranscript from "./chat/ChatTranscript.vue";
import ChatPending from "./chat/ChatPending.vue";
import ChatActivity from "./chat/ChatActivity.vue";
import ContextMeter from "./chat/ContextMeter.vue";
import ChatActions from "./chat/ChatActions.vue";
import { vChatCornerClearance } from "./chat/corner-clearance";
import { developmentUuidPattern } from "../ai/conversation-record";
import DictationNotice from "../dictation/DictationNotice.vue";
import {
  dictation,
  dictationLevel,
  confirmation,
  dictationSettingsRequested,
  noticePresentation,
  ownsDictation,
  stopRecording,
  type Notice,
} from "../dictation/runtime";
const PluginDevelopment = defineAsyncComponent(
  () => import("../plugins/PluginDevelopment.vue"),
);
import ErrorActions from "../errors/ErrorActions.vue";
import { captureIncident } from "../errors/runtime";

const props = withDefaults(
  defineProps<{
    navigationId?: string;
    navigationOpen?: boolean;
    navigationInline?: boolean;
    showNavigation?: boolean;
    workspaceScope?: string;
    conversationId?: string;
    focusComposerOnOpen?: boolean;
    dictationShortcut?: ShortcutHint;
    embedded?: boolean;
    openingInHost?: boolean;
    fixedChatMode?: boolean;
    presentation?: PresentationValue;
  }>(),
  { navigationOpen: false },
);
const emit = defineEmits<{
  openNavigation: [event: MouseEvent];
  composerFocused: [];
  opening: [pending: boolean];
  presentation: [value: PresentationValue];
  navigate: [target: ViewTarget, presentation?: PresentationValue];
  investigate: [issue: ActionIssue, workKey: string, split: boolean];
}>();
const paneVisible = inject(paneVisibility, undefined);
const visible = computed(() => paneVisible?.value ?? true);
const chat = computed(() =>
  props.workspaceScope
    ? workspaceChat(props.workspaceScope, props.conversationId)
    : undefined,
);
watch(
  [chat, visible],
  ([current, shown], _, cleanup) => {
    if (current && shown) cleanup(showChat(current.state));
  },
  { immediate: true },
);
function retiredSetupQuestion(question: ConversationQuestion) {
  return (
    !!props.workspaceScope &&
    isRetiredSetupQuestion(
      props.workspaceScope,
      props.conversationId ?? "legacy",
      question,
    )
  );
}
const questions = computed(
  () =>
    chat.value?.state.questions?.map((question) =>
      question.status === "pending" && retiredSetupQuestion(question)
        ? { ...question, status: "superseded" as const }
        : question,
    ) ?? [],
);
const questionActionPending = computed(() => {
  const id = chat.value?.state.questionActionPending;
  const question = chat.value?.state.questions?.find(
    (question) => question.id === id,
  );
  return question && retiredSetupQuestion(question) ? undefined : id;
});
const activeQuestion = computed(() =>
  questions.value.find((q) => q.status === "pending"),
);
const questionTextId = useId();
const questionPanelId = useId();
const questionCollapsed = ref(false);
watch([chat, () => activeQuestion.value?.id], () => {
  questionCollapsed.value = false;
});
const questionPreview = shallowRef<ConversationQuestion["preview"]>();
const previewTitleId = useId();
watch(chat, () => {
  questionPreview.value = undefined;
});
async function answerQuestion(response: QuestionResponse) {
  try {
    actionError.value = "";
    chatScroll.follow();
    await chat.value?.answerQuestion(response);
  } catch (error) {
    actionError.value = error;
  }
}
async function sendMessage(kind: "steering" | "followUp") {
  if (activeQuestion.value)
    await answerQuestion({
      questionId: activeQuestion.value.id,
      text: chat.value!.state.draft,
    });
  else {
    accessRequested.value = true;
    if (accessReadError.value) {
      errorDismissed.value = false;
      return;
    }
    if (!chat.value?.state.running) chatScroll.follow();
    await chat.value?.send(kind);
  }
}
async function retryQuestionAction() {
  try {
    actionError.value = "";
    await chat.value?.retryQuestionAction(questionActionPending.value!);
  } catch (error) {
    actionError.value = error;
  }
}
const saveFailureDismissed = ref(false);
const saveRetryError = ref<unknown>("");
const retryingSave = ref(false);
const unsaved = computed(() => !!chat.value?.state.unsaved);
watch([chat, unsaved], ([owner], [previous]) => {
  saveFailureDismissed.value = false;
  saveRetryError.value = "";
  if (owner !== previous) retryingSave.value = false;
});
async function retryConversationSave() {
  if (retryingSave.value) return;
  const owner = chat.value;
  saveFailureDismissed.value = false;
  retryingSave.value = true;
  saveRetryError.value = "";
  try {
    await owner?.retrySave();
  } catch (cause) {
    if (chat.value === owner) saveRetryError.value = cause;
  } finally {
    if (chat.value === owner) retryingSave.value = false;
  }
}
const dictationPhase = computed(() =>
  props.workspaceScope &&
  ownsDictation(props.workspaceScope, props.conversationId ?? "legacy")
    ? dictation.owner?.phase
    : undefined,
);
const localNotice = ref<Notice | null>(null);
const noticeId = Symbol();
const notice = computed(
  () => chat.value?.state.dictationNotice ?? localNotice.value,
);
watch(
  [
    notice,
    confirmation,
    noticePresentation,
    visible,
    () => props.navigationOpen,
  ],
  () => {
    if (
      visible.value &&
      notice.value &&
      !confirmation.value &&
      !props.navigationOpen
    ) {
      if (!noticePresentation.value) noticePresentation.value = noticeId;
    } else if (noticePresentation.value === noticeId)
      noticePresentation.value = null;
  },
  { immediate: true },
);
const dictationStatus = computed(() =>
  dictationPhase.value
    ? t(
        dictationPhase.value === "recording"
          ? "dictation.recording"
          : dictationPhase.value === "transcribing"
            ? "dictation.transcribing"
            : "dictation.permission",
      )
    : chat.value?.state.dictationInserted
      ? t("dictation.inserted")
      : "",
);
async function dictate() {
  if (!canDictate.value) return false;
  if (dictationPhase.value === "recording") await stopRecording();
  else if (dictation.model !== "ready") localNotice.value = "model";
  else {
    composer.value?.focus();
    await chat.value?.dictate();
  }
  return true;
}
async function stopDictationOnEnter(event: KeyboardEvent): Promise<void> {
  if (
    dictationPhase.value !== "recording" ||
    event.key !== "Enter" ||
    event.isComposing ||
    event.shiftKey ||
    event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    (event.target instanceof Element &&
      event.target.closest(
        'dialog[open], [popover]:popover-open:not([role="tooltip"])',
      ))
  )
    return;
  event.preventDefault();
  event.stopPropagation();
  if (!event.repeat) await stopRecording();
}
async function dismissNotice() {
  if (chat.value) chat.value.state.dictationNotice = null;
  localNotice.value = null;
  await nextTick();
  composer.value?.focus();
  restoreSelection();
}
const development = computed(() => chat.value?.state.development);
const canSwitchMode = computed(
  () =>
    !props.fixedChatMode &&
    !!chat.value &&
    (!!development.value ||
      new RegExp(developmentUuidPattern).test(props.conversationId ?? "")),
);
const modeUnavailable = computed(() => {
  const state = chat.value?.state;
  if (state?.unsaved || state?.loadError)
    return t("pluginDevelopment.modeUnavailable");
  if (
    state?.running ||
    state?.submitting ||
    state?.questionBusy ||
    state?.switchingMode ||
    dictationPhase.value
  )
    return t("pluginDevelopment.modeBusy");
  return undefined;
});
const developmentCovered = ref(false);
const loadError = computed(() => chat.value?.state.loadError);
const awaitingHistory = computed(
  () =>
    chat.value?.state.hydrated === false &&
    !chat.value.state.ephemeral &&
    !chat.value.state.outgoing,
);
watch(
  () => awaitingHistory.value && !loadError.value,
  (pending) => emit("opening", pending),
  { immediate: true },
);
watch(
  loadError,
  (failure) => {
    if (failure) captureIncident("conversation", failure, props.workspaceScope);
  },
  { immediate: true },
);
const aiStatus = computed(() => chat.value?.state.status);
useCatalogRefresh(
  () => (visible.value ? props.workspaceScope : undefined),
  () => aiStatus.value?.config?.connectionId,
);
const settings = computed(() =>
  props.workspaceScope && aiStatus.value?.config
    ? workspaceAiSettings(
        props.workspaceScope,
        aiStatus.value.config.connectionId,
      )
    : undefined,
);
const connections = computed(() =>
  props.workspaceScope && !props.fixedChatMode
    ? workspaceChatConnections(props.workspaceScope)
    : undefined,
);
const connectionInventory = computed(() => connections.value?.state.result);
const checkingConnections = computed(() => connections.value?.state.checking);
const needsConnectionInventory = computed(() => {
  const status = aiStatus.value;
  return (
    !!connections.value &&
    !!status &&
    !status.available &&
    !status.config &&
    !status.reason &&
    status.modelInherited !== false
  );
});
watch(
  [connections, needsConnectionInventory],
  ([service, needsInventory]) => {
    if (needsInventory && service && !service.state.result)
      void service.check();
  },
  { immediate: true },
);
const accessNotice = computed(() => {
  const status = aiStatus.value;
  if (
    !connections.value ||
    loadError.value ||
    activeQuestion.value ||
    status?.available
  )
    return undefined;
  if (
    status?.config ||
    status?.modelInherited === false ||
    status?.reason === "native.ai.storage.associationRequired"
  )
    return { text: t("chat.checkConnection") };
  if (needsConnectionInventory.value) {
    if (connectionInventory.value === "present")
      return { text: t("chat.selectConnection") };
  } else if (status || chat.value?.state.error) return undefined;
  if (connectionInventory.value === "empty")
    return { text: t("chat.noConnection"), unconfigured: true };
  return undefined;
});
const canShowAccessWelcome = computed(() => {
  const state = chat.value?.state;
  return (
    state &&
    !props.fixedChatMode &&
    !loadError.value &&
    !activeQuestion.value &&
    !questionActionPending.value &&
    !dictationPhase.value &&
    !state.running &&
    !state.selectionError &&
    !state.selectionUncertain
  );
});
const showAccessWelcome = computed(
  () => canShowAccessWelcome.value && accessNotice.value?.unconfigured,
);
const awaitingAccess = computed(
  () =>
    canShowAccessWelcome.value &&
    chat.value?.state.ephemeral === false &&
    ((needsConnectionInventory.value && !connectionInventory.value) ||
      (!aiStatus.value && !chat.value.state.error)),
);
const accessRequested = ref(false);
watch(chat, () => (accessRequested.value = false));
const accessNoticeId = useId();
const accessReadError = computed(() => {
  const state = chat.value?.state;
  const status = aiStatus.value;
  if (
    props.fixedChatMode ||
    loadError.value ||
    state?.selectionUncertain ||
    accessNotice.value
  )
    return undefined;
  if (state?.error === "ai.aiAccessOrConversationHistoryCouldNotBeRead")
    return state.error;
  if (
    needsConnectionInventory.value &&
    connectionInventory.value === "unreadable"
  )
    return "chat.accessReadFailed";
  if (state?.ephemeral && settings.value?.state.error)
    return "ai.modelChoicesCouldNotBeRead";
  if (
    status &&
    !status.config &&
    status.modelInherited !== false &&
    status.reason !== "native.ai.storage.associationRequired"
  )
    return status.reason ?? undefined;
  return undefined;
});
const deferAccessError = computed(
  () => chat.value?.state.ephemeral && !accessRequested.value,
);
const canSendBeforeAccessCheck = computed(
  () =>
    !accessNotice.value &&
    ((!aiStatus.value && !chat.value?.state.error) ||
      (deferAccessError.value && !!accessReadError.value)),
);
const retryingAccess = ref(false);
async function retryAccess() {
  if (retryingAccess.value || checkingConnections.value) return;
  retryingAccess.value = true;
  try {
    const owner = chat.value;
    const inventory = needsConnectionInventory.value
      ? connections.value?.check()
      : undefined;
    if (settings.value?.state.error) await settings.value.refresh();
    await Promise.all([owner?.refresh(), inventory]);
  } finally {
    retryingAccess.value = false;
  }
}
function openAiSettings() {
  emit("navigate", { kind: "view", viewId: "settings", contentId: "ai" });
}
const waiting = computed(
  () =>
    chat.value?.state.pending.filter(
      (message) =>
        message.state === "pending" &&
        message.id !== chat.value?.state.startingInputId,
    ) ?? [],
);
const showPending = ref(false);
watch(
  [chat, () => waiting.value.length > 0],
  ([, hasWaiting], _, onCleanup) => {
    showPending.value = false;
    if (!hasWaiting) return;
    const timer = setTimeout(() => (showPending.value = true), 250);
    onCleanup(() => clearTimeout(timer));
  },
  { immediate: true },
);
const pending = computed(() => (showPending.value ? waiting.value : []));
const pendingReferences = computed(() =>
  mergeReferences(pending.value.flatMap((message) => message.references ?? [])),
);
const submittedReferences = computed(() =>
  mergeReferences([
    ...(chat.value?.state.runReferences ?? []),
    ...(chat.value?.state.pending
      .filter((input) => input.state === "consumed")
      .flatMap((input) => input.references ?? []) ?? []),
  ]),
);
const displayedTranscript = computed(() => {
  const state = chat.value?.state;
  if (!state) return [];
  return state.outgoing
    ? [...state.transcript, state.outgoing.message]
    : state.transcript;
});
const hasHistory = computed(
  () =>
    !!(
      chat.value?.state.questions?.length ||
      displayedTranscript.value.length ||
      chat.value?.state.activeWork ||
      chat.value?.state.workBlocks?.length ||
      chat.value?.state.pluginNotices?.length
    ),
);
const showModel = computed(
  () =>
    chat.value?.state.selectionError ||
    chat.value?.state.selectionUncertain ||
    (aiStatus.value?.modelInherited === false && !aiStatus.value.available) ||
    (aiStatus.value?.available &&
      (settings.value?.state.settings?.showInlineModel ||
        settings.value?.state.error ||
        aiStatus.value.modelError ||
        !aiStatus.value.selectedModel)),
);
const root = useTemplateRef<HTMLElement>("root");
const scroll = useTemplateRef<HTMLElement>("scroll");
const transcriptContent = useTemplateRef<HTMLElement>("transcriptContent");
const questionBody = useTemplateRef<HTMLElement>("questionBody");
watchPostEffect((cleanup) => {
  const current = chat.value;
  const token = current?.unreadReply;
  if (!token || !visible.value || typeof IntersectionObserver === "undefined")
    return;
  let target: Element | undefined | null;
  if (token.startsWith("question:")) {
    if (
      questionCollapsed.value ||
      token !== `question:${activeQuestion.value?.id}`
    )
      return;
    target = questionBody.value?.querySelector(".question-text");
  } else {
    const [, position, timestamp] = token.split(":");
    const index = Number(position) - (current.state.messageOffset ?? 0);
    const message = current.state.transcript[index];
    if (
      message?.role !== "assistant" ||
      String(message.timestamp) !== timestamp
    )
      return;
    const ends = transcriptContent.value?.querySelectorAll(
      `[data-reply-end="${index}"]`,
    );
    target = ends?.item(ends.length - 1);
  }
  if (!target) return;
  let observing = true;
  const observer = new IntersectionObserver((entries) => {
    if (
      observing &&
      entries.at(-1)?.isIntersecting &&
      visible.value &&
      target.isConnected &&
      !document.hidden &&
      document.hasFocus() &&
      !document.querySelector("dialog[open]")
    )
      current.markRead(token);
  });
  const check = () => {
    observer.disconnect();
    observer.observe(target);
  };
  check();
  window.addEventListener("focus", check);
  document.addEventListener("visibilitychange", check);
  document.addEventListener("close", check, true);
  cleanup(() => {
    observing = false;
    observer.disconnect();
    window.removeEventListener("focus", check);
    document.removeEventListener("visibilitychange", check);
    document.removeEventListener("close", check, true);
  });
});
const composer = useTemplateRef<InstanceType<typeof ChatComposer>>("composer");
const canDictate = computed(
  () =>
    dictationPhase.value === "recording" ||
    (!!composer.value &&
      !showAccessWelcome.value &&
      (!activeQuestion.value || !questionCollapsed.value) &&
      !loadError.value &&
      dictation.supported &&
      !dictation.busy),
);
const accessWelcome =
  useTemplateRef<InstanceType<typeof ChatAccessWelcome>>("accessWelcome");
watch(showAccessWelcome, async (show) => {
  const owner = chat.value;
  if (!show || !composer.value?.$el.contains(document.activeElement)) return;
  await nextTick();
  if (
    owner === chat.value &&
    !composer.value &&
    document.activeElement === document.body
  )
    accessWelcome.value?.focus();
});
watch(
  [composer, accessWelcome, () => props.focusComposerOnOpen],
  ([control, welcome, requested]) => {
    if (control) restoreSelection();
    const target = control ?? welcome;
    if (!requested || !target) return;
    target.focus();
    emit("composerFocused");
  },
  { flush: "post" },
);
const actionError = ref<unknown>("");
const errorDismissed = ref(false);
const resumingResponse = ref(false);
const responseWork = computed(() => {
  const state = chat.value?.state;
  const work = state?.workBlocks.at(-1);
  if (
    !work ||
    work.startMessageCount === undefined ||
    work.messageCount !== state?.transcript.length
  )
    return;
  return work.issues?.some((issue) => issue.kind === "response")
    ? work
    : undefined;
});
const resumableRun = computed(() => {
  const state = chat.value?.state;
  const status = state?.status;
  return !resumingResponse.value &&
    !state?.running &&
    !unsaved.value &&
    !state?.selectionUncertain &&
    !activeQuestion.value &&
    !questionActionPending.value &&
    status?.available &&
    status.selectedModel &&
    !status.modelError
    ? responseWork.value?.id
    : undefined;
});
async function resumeResponse(runId: string) {
  const owner = chat.value;
  if (!owner || resumableRun.value !== runId) return;
  resumingResponse.value = true;
  actionError.value = "";
  chatScroll.follow();
  try {
    await owner.resumeResponse(runId);
  } catch (error) {
    if (owner === chat.value) actionError.value = error;
  } finally {
    resumingResponse.value = false;
    await nextTick();
    if (owner === chat.value && document.activeElement === document.body)
      composer.value?.focus();
  }
}
function investigate(issue: ActionIssue, workKey: string) {
  emit("investigate", issue, workKey, (scroll.value?.clientWidth ?? 0) > 760);
}
watch(
  [scroll, () => chat.value?.state.workBlocks],
  ([container], _, onCleanup) => {
    const state = chat.value?.state;
    if (!container || !state?.recoveryFocus) return;
    const frame = requestAnimationFrame(() => {
      if (!container.isConnected) return;
      const trigger = Array.from(
        container.querySelectorAll<HTMLButtonElement>("[data-recovery-key]"),
      ).find((button) => button.dataset.recoveryKey === state.recoveryFocus);
      if (!trigger) return;
      state.recoveryFocus = undefined;
      trigger.focus();
    });
    onCleanup(() => cancelAnimationFrame(frame));
  },
  { flush: "post" },
);
const representedWorkError = computed(() => {
  const state = chat.value?.state;
  const work = state?.workBlocks?.at(-1);
  return !state?.running &&
    !responseWork.value &&
    !questionActionPending.value &&
    work?.outcome === "error" &&
    work.startMessageCount !== undefined &&
    work.messageCount === state?.transcript.length &&
    typeof state?.error === "string" &&
    ((state.error.startsWith("native.ai.protocol.") &&
      modelRequestError(state?.error) !== undefined) ||
      [
        "native.ai.response.interrupted",
        "native.ai.response.idleTimeout",
        "ai.theResponseFailedCheckAIAccessReconnectIfYour",
      ].includes(String(state?.error)))
    ? state?.error
    : undefined;
});
const presentedError = computed(() => {
  if (actionError.value) return actionError.value;
  if (accessReadError.value)
    return deferAccessError.value ? undefined : accessReadError.value;
  const state = chat.value?.state;
  if (
    state?.selectionUncertain &&
    state.error === "ai.aiAccessOrConversationHistoryCouldNotBeRead"
  )
    return undefined;
  const lastWork = state?.workBlocks.at(-1);
  const knownDisconnect =
    state?.error === "executor-disconnected" &&
    lastWork?.messageCount === state.transcript.length &&
    lastWork.startMessageCount !== undefined &&
    lastWork.issues?.some(
      (issue) => issue.kind === "action" && issue.outcome === "unconfirmed",
    );
  if (
    knownDisconnect ||
    representedWorkError.value ||
    responseWork.value?.issues?.some(
      (issue) => issue.kind === "response" && issue.error === state?.error,
    )
  )
    return undefined;
  return !unsaved.value && state?.error;
});
const startFirstStep = inject(startFirstStepKey, undefined);
const firstDay = computed(() =>
  startFirstStep && props.workspaceScope
    ? firstDayState(props.workspaceScope)
    : undefined,
);
const suppressFirstSteps = computed(() => {
  const value = props.presentation;
  return (
    !!value &&
    typeof value === "object" &&
    "suppressFirstSteps" in value &&
    value.suppressFirstSteps === true
  );
});
const eligibleForFirstSteps = computed(() => {
  const state = chat.value?.state;
  const status = aiStatus.value;
  const firstDayRecord = firstDay.value?.snapshot?.record;
  const conversationId = props.conversationId;
  if (
    !conversationId ||
    !state ||
    props.fixedChatMode ||
    suppressFirstSteps.value ||
    development.value ||
    hasHistory.value ||
    awaitingHistory.value ||
    awaitingAccess.value ||
    accessNotice.value ||
    accessReadError.value ||
    loadError.value ||
    state.error ||
    state.selectionError ||
    state.selectionUncertain ||
    unsaved.value ||
    state.running ||
    state.submitting ||
    state.pending.length ||
    !status?.available ||
    status.modelError ||
    !(firstDay.value?.desiredVisibility ?? firstDayRecord?.showSuggestions) ||
    Object.values(firstDayRecord?.started ?? {}).includes(conversationId)
  )
    return false;
  return firstDayRecord?.stage === "complete";
});
const files = computed(() =>
  props.workspaceScope ? workspaceSession(props.workspaceScope) : undefined,
);
function referenceLabel(path: string) {
  return workspaceReferenceLabel(path, files.value?.aboutPath);
}
const hasSavedTasks = ref<boolean | null>(null);
watch(
  [
    () => props.workspaceScope,
    () => props.conversationId,
    () =>
      visible.value &&
      eligibleForFirstSteps.value &&
      !firstDay.value?.snapshot?.record?.started.taskView,
    () => files.value?.contentRevision,
  ],
  ([scope, , probe, revision], _, cleanup) => {
    hasSavedTasks.value = null;
    if (!scope || !probe) return;
    let active = true;
    cleanup(() => {
      active = false;
    });
    void firstDayHasTasks(scope, revision).then((hasTasks) => {
      if (active) hasSavedTasks.value = hasTasks;
    });
  },
  { immediate: true },
);
const firstSteps = computed(() =>
  eligibleForFirstSteps.value
    ? remainingFirstSteps(
        firstDay.value?.snapshot?.record,
        hasSavedTasks.value,
      ).filter((id) => !firstDay.value?.dismissing.has(id))
    : [],
);
const recommendations = computed(() =>
  recommendedFirstSteps(firstSteps.value, hasSavedTasks.value),
);
const firstStepsView =
  useTemplateRef<InstanceType<typeof FirstSteps>>("firstStepsView");
const firstStepsError = shallowRef<unknown>();
watch(chat, () => {
  firstStepsError.value = undefined;
});
async function startSuggestion(suggestion: FirstStepChoice) {
  const { workspaceScope, conversationId } = props;
  if (
    !workspaceScope ||
    !conversationId ||
    !firstSteps.value.includes(suggestion)
  )
    return;
  const source = chat.value;
  try {
    await startFirstStep?.(workspaceScope, conversationId, suggestion);
  } catch (error) {
    if (chat.value === source) firstStepsError.value = error;
  }
}
async function hideSuggestion(suggestion: FirstStepChoice) {
  const scope = props.workspaceScope;
  if (!scope || !firstSteps.value.includes(suggestion)) return;
  const source = chat.value;
  firstStepsError.value = undefined;
  try {
    await Promise.all([
      dismissFirstStep(scope, suggestion),
      nextTick().then(() => {
        if (
          chat.value === source &&
          visible.value &&
          !firstStepsView.value?.focusRecommended()
        )
          composer.value?.focus();
      }),
    ]);
  } catch (error) {
    if (chat.value === source) firstStepsError.value = error;
  }
}
async function hideFirstSteps() {
  if (!props.workspaceScope) return;
  const source = chat.value;
  const saved = setFirstStepsVisible(props.workspaceScope, false);
  await nextTick();
  if (chat.value === source && visible.value) composer.value?.focus();
  try {
    await saved;
  } catch {
    if (chat.value === source)
      firstStepsError.value = "firstSteps.visibilityFailed";
  }
}
const providerRejected = computed(
  () => presentedError.value === "native.ai.protocol.providerRejected",
);
watch([chat, presentedError], () => {
  errorDismissed.value = false;
});
watch(chat, () => {
  actionError.value = "";
});
async function dismissError() {
  retainProviderErrorDismissal();
  errorDismissed.value = true;
  await nextTick();
  composer.value?.focus();
}
const initial =
  props.presentation &&
  typeof props.presentation === "object" &&
  !Array.isArray(props.presentation)
    ? (props.presentation as Record<string, PresentationValue>)
    : {};
const providerErrorWork = computed(() => {
  const state = chat.value?.state;
  const work = state?.workBlocks.at(-1);
  return providerRejected.value &&
    state &&
    state.error === presentedError.value &&
    work?.outcome === "error" &&
    work.messageCount === state.transcript.length
    ? work.id
    : undefined;
});
let dismissedProviderWork =
  typeof initial.dismissedProviderWork === "string"
    ? initial.dismissedProviderWork
    : undefined;
const providerErrorWasDismissed = computed(
  () =>
    !!providerErrorWork.value &&
    providerErrorWork.value === initial.dismissedProviderWork,
);
function retainProviderErrorDismissal() {
  if (!providerErrorWork.value) return;
  dismissedProviderWork = providerErrorWork.value;
  publishPresentation();
}
const greetingKey = chooseGreeting(initial.greetingKey);
const greetingSeen = initial.greetingSeen === true;
const greetingText = computed(
  () =>
    ({
      "navigation.goodToSeeYou": t("navigation.goodToSeeYou"),
      "chat.greetingOnYourMind": t("chat.greetingOnYourMind"),
      "chat.greetingBegin": t("chat.greetingBegin"),
      "chat.greetingRoom": t("chat.greetingRoom"),
      "chat.greetingThread": t("chat.greetingThread"),
      "chat.greetingSpace": t("chat.greetingSpace"),
    })[greetingKey],
);
const position = (value: PresentationValue | undefined): number =>
  typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : 0;
let scrollTop = position(initial.scrollTop);
let selectionStart = position(initial.selectionStart);
let selectionEnd = position(initial.selectionEnd);
let selectionDirection: "forward" | "backward" | "none" =
  initial.selectionDirection === "forward" ||
  initial.selectionDirection === "backward"
    ? initial.selectionDirection
    : "none";
let lastPresentation = "";
const developmentPresentation = shallowRef<PresentationValue>(
  initial.development ?? null,
);
function publishPresentation(): void {
  const value = {
    scrollTop,
    selectionStart,
    selectionEnd,
    selectionDirection,
    greetingKey,
    greetingSeen: true,
    ...(suppressFirstSteps.value ? { suppressFirstSteps: true } : {}),
    ...(dismissedProviderWork ? { dismissedProviderWork } : {}),
    ...(developmentPresentation.value !== null
      ? { development: developmentPresentation.value }
      : {}),
  };
  const encoded = JSON.stringify(value);
  if (encoded === lastPresentation) return;
  lastPresentation = encoded;
  emit("presentation", value);
}
function captureSelection(event: Event): void {
  if (!(event.target instanceof HTMLTextAreaElement)) return;
  selectionStart = event.target.selectionStart;
  selectionEnd = event.target.selectionEnd;
  selectionDirection = event.target.selectionDirection;
  if (
    chat.value &&
    (event.type !== "select" || document.activeElement === event.target)
  )
    chat.value.state.draftSelection = {
      start: selectionStart,
      end: selectionEnd,
      direction: selectionDirection,
    };
  publishPresentation();
}
const chatScroll = useChatScroll(
  scroll,
  transcriptContent,
  computed(() => visible.value && hasHistory.value),
  Object.hasOwn(initial, "scrollTop") ? scrollTop : undefined,
  (top) => {
    scrollTop = top;
    publishPresentation();
  },
  () => void chat.value?.loadOlder(),
);
const captureScroll = chatScroll.capture;
function scrollToEnd() {
  scroll.value?.focus({ preventScroll: true });
  chatScroll.follow();
}
function restoreSelection(): void {
  const field = root.value?.querySelector("textarea");
  const retained =
    dictationPhase.value || chat.value?.state.dictationInserted
      ? chat.value?.state.draftSelection
      : null;
  field?.setSelectionRange(
    retained?.start ?? selectionStart,
    retained?.end ?? selectionEnd,
    retained?.direction ?? selectionDirection,
  );
}
watch(
  settings,
  (service) => {
    if (service && !service.state.settings) void service.refresh();
  },
  { immediate: true },
);
onMounted(async () => {
  void chat.value?.refresh();
  await nextTick();
  restoreSelection();
});
onBeforeUnmount(() => {
  if (noticePresentation.value === noticeId) noticePresentation.value = null;
  captureScroll();
  publishPresentation();
});
watch(
  () => chat.value?.state.draft,
  async () => {
    await nextTick();
    restoreSelection();
  },
  { flush: "post" },
);
watch(
  [settings, () => settings.value?.state.settings?.chat?.model],
  ([service, model], [previousService, previousModel]) => {
    if (
      service &&
      service === previousService &&
      model !== previousModel &&
      chat.value &&
      !chat.value.state.running &&
      !loadError.value
    )
      void chat.value.refresh();
  },
);
async function recall(): Promise<void> {
  await chat.value?.recallPending();
  composer.value?.focus();
}
async function attach(): Promise<void> {
  const owner = chat.value;
  await owner?.pickAttachments();
  if (chat.value === owner) composer.value?.focus();
}
function attachDroppedFiles(event: CustomEvent<string>) {
  if (!composer.value || loadError.value || props.navigationOpen) return;
  void chat.value?.attachDroppedFiles(event.detail);
}
const openInNewTab = inject(openInNewTabKey, undefined);
let referenceNavigation = 0;
async function openReference(
  reference: ContentReference,
  useDefaultApplication = false,
  inNewTab = false,
): Promise<void> {
  if (inNewTab && !openInNewTab) return;
  const scope = props.workspaceScope,
    owner = chat.value;
  const navigation = ++referenceNavigation;
  actionError.value = "";
  errorDismissed.value = false;
  if (!scope || reference.workspaceId !== scope) {
    actionError.value = "references.invalid";
    return;
  }
  const current = () =>
    !!root.value && chat.value === owner && navigation === referenceNavigation;
  try {
    let path = reference.path;
    if (reference.kind === "live") {
      if (
        useDefaultApplication &&
        !workspaceDocumentKind(reference.path, files.value?.aboutPath)
      ) {
        const reply = await filesRequest({
          workspaceId: scope,
          operation: "openExternal",
          reference,
        });
        if (reply.status !== "ok")
          throw new Error("native.files.external.openFailed");
        if (!reply.document) return;
        path = reply.document.path;
      } else {
        path = (await resolveReference(scope, reference)).path;
      }
    }
    if (!current()) return;
    const workspaceDocument =
      reference.kind === "live" &&
      workspaceDocumentKind(path, files.value?.aboutPath);
    if (workspaceDocument) {
      const presentation = { workspaceDocument };
      if (inNewTab) openInNewTab?.(workspaceContextTarget, presentation);
      else emit("navigate", workspaceContextTarget, presentation);
      return;
    }
    const target: ViewTarget = {
      kind: "view",
      viewId: "files",
      contentId: path,
      ...(reference.kind === "historical"
        ? { revision: reference.revision }
        : {}),
    };
    if (inNewTab)
      openInNewTab?.(
        target,
        reference.kind === "live" ? { reference } : undefined,
      );
    else if (reference.kind === "live") emit("navigate", target, { reference });
    else emit("navigate", target);
  } catch (error) {
    if (current()) actionError.value = error;
  }
}
async function removeReference(reference: ContentReference): Promise<void> {
  const owner = chat.value;
  actionError.value = "";
  errorDismissed.value = false;
  try {
    await owner?.removeReference(reference);
    if (chat.value === owner) composer.value?.focus();
  } catch (error) {
    if (chat.value === owner) actionError.value = error;
  }
}
const titleId = useId();
const title = useTemplateRef<HTMLElement>("title");
const chatActions =
  useTemplateRef<InstanceType<typeof ChatActions>>("chatActions");
const focusModeMenu = ref(false);
async function changeMode() {
  const owner = chat.value;
  if (!owner || modeUnavailable.value) return;
  actionError.value = "";
  try {
    await owner.setDevelopmentMode(!development.value);
    if (chat.value === owner) focusModeMenu.value = true;
  } catch (error) {
    if (chat.value === owner) actionError.value = error;
  }
}
const developmentView =
  useTemplateRef<InstanceType<typeof PluginDevelopment>>("developmentView");
watch(
  [focusModeMenu, developmentView, chatActions],
  () => {
    if (!focusModeMenu.value) return;
    if (development.value && developmentView.value)
      developmentView.value.focusTitle();
    else if (!development.value && chatActions.value) chatActions.value.focus();
    else return;
    focusModeMenu.value = false;
  },
  { flush: "post" },
);
defineExpose({
  canDictate,
  dictate,
  focusTitle: () =>
    development.value
      ? developmentView.value?.focusTitle()
      : props.embedded
        ? composer.value?.focus()
        : title.value?.focus(),
});
</script>

<template>
  <component
    :is="embedded ? 'div' : 'main'"
    ref="root"
    class="chat-pane"
    :aria-labelledby="embedded || development ? undefined : titleId"
    @chat-file-drop="attachDroppedFiles"
    @keydown.capture="stopDictationOnEnter"
    @select.capture="captureSelection"
    @input.capture="captureSelection"
    @keyup.capture="captureSelection"
    @pointerup.capture="captureSelection"
    @focusout.capture="captureSelection"
  >
    <header v-if="!embedded && !development" class="pane-header">
      <div class="pane-heading">
        <SituateIconButton
          class="open-navigation"
          :class="{ 'navigation-visible': showNavigation }"
          icon="menu"
          :label="t('navigation.openNavigation')"
          :aria-haspopup="navigationInline ? undefined : 'dialog'"
          :aria-controls="navigationInline ? undefined : navigationId"
          :aria-expanded="navigationInline ? undefined : navigationOpen"
          @click="$emit('openNavigation', $event)"
        />
        <SituateIcon class="chat-icon" name="chat" />
        <h1
          :id="titleId"
          ref="title"
          tabindex="-1"
          :data-localization-content="chat?.state.title ? 'user' : undefined"
        >
          {{ chat?.state.title || t("navigation.newChat") }}
        </h1>
      </div>
      <div class="pane-tools">
        <SituateIconButton
          icon="split"
          :label="t('navigation.splitPane')"
          disabled
        />
        <SituateIconButton
          icon="close"
          :label="t('navigation.closePane')"
          disabled
        />
      </div>
    </header>
    <component
      :is="development ? PluginDevelopment : 'div'"
      v-chat-corner-clearance="!development && canSwitchMode"
      ref="developmentView"
      :key="
        development
          ? `${workspaceScope}:${conversationId ?? 'development'}`
          : 'chat'
      "
      class="chat-body"
      @covered="developmentCovered = $event"
      @change-mode="changeMode"
      @presentation="
        developmentPresentation = $event;
        publishPresentation();
      "
      v-bind="
        development
          ? {
              title: chat?.state.title || t('navigation.newChat'),
              scope: workspaceScope!,
              conversation: conversationId,
              activity: chat?.state.toolActivity ?? [],
              presentation: developmentPresentation,
              failed: !!loadError,
              canSwitch: canSwitchMode,
              modeUnavailable,
            }
          : {}
      "
    >
      <template #navigation>
        <SituateIconButton
          v-if="development && showNavigation"
          icon="menu"
          :label="t('navigation.openNavigation')"
          :aria-controls="navigationInline ? undefined : navigationId"
          :aria-expanded="navigationInline ? undefined : navigationOpen"
          @click="$emit('openNavigation', $event)"
        />
      </template>
      <ChatActions
        v-if="
          !development &&
          canSwitchMode &&
          !awaitingHistory &&
          !loadError &&
          !showAccessWelcome
        "
        ref="chatActions"
        class="regular-chat-actions"
        can-switch
        :mode-unavailable="modeUnavailable"
        @change-mode="changeMode"
      />
      <SituateErrorScreen
        v-if="awaitingHistory && loadError && !development"
        :title="t('layoutHost.viewFailed')"
        :message="localizeError(loadError)"
      >
        <template #actions>
          <SituateButton @click="chat?.refresh()">{{
            t("layoutHost.retry")
          }}</SituateButton>
          <SituateButton
            v-if="embedded"
            variant="secondary"
            @click="emit('navigate', { kind: 'empty' })"
          >
            {{ t("layoutHost.chooseView") }}
          </SituateButton>
          <ErrorActions
            boundary="conversation"
            :error="loadError"
            :scope="workspaceScope"
          />
        </template>
      </SituateErrorScreen>
      <SituateLoading
        v-else-if="awaitingHistory && !loadError && !openingInHost"
        pending
        :label="t('layoutHost.openingConversation')"
      />
      <div
        v-if="loadError && (!awaitingHistory || development)"
        class="chat-load-error"
        role="alert"
      >
        <span>{{ localizeError(loadError) }}</span>
        <ErrorActions
          boundary="conversation"
          :error="loadError"
          :scope="workspaceScope"
        />
      </div>
      <div
        v-if="!awaitingHistory"
        class="empty-chat"
        :class="{
          'has-history': hasHistory,
          'development-chat': development,
          'has-access-welcome': showAccessWelcome,
          'has-first-steps': firstSteps.length > 0,
        }"
      >
        <div class="welcome">
          <FirstSteps
            v-if="firstSteps.length"
            ref="firstStepsView"
            class="first-steps-scroll"
            :suggestions="firstSteps"
            :recommended="recommendations"
            :starting="firstDay?.starting ?? false"
            @start="startSuggestion"
            @dismiss="hideSuggestion"
            @hide="hideFirstSteps"
          />
          <ChatGreeting
            v-else-if="!hasHistory && !accessNotice"
            :text="development ? t('pluginDevelopment.welcome') : greetingText"
            :active="!greetingSeen"
            :covered="navigationOpen || (!!development && developmentCovered)"
          />
          <div
            v-if="chat"
            v-show="hasHistory"
            ref="scroll"
            class="transcript-scroll"
            :class="{
              'transcript-scroll--faded': chatScroll.awayFromEnd.value,
              'transcript-scroll--has-earlier': chat.state.historyBefore,
            }"
            tabindex="-1"
            @scroll="captureScroll"
            @wheel.passive="chatScroll.wheel"
            @keydown.up.down.page-up.page-down.home.end.space.tab="
              chatScroll.noteScrollInput
            "
            @touchmove.passive="chatScroll.noteScrollInput"
            @pointerdown.self="chatScroll.noteScrollInput"
            @focusin="chatScroll.revealFocusedControl"
            @click.capture="chatScroll.inspect"
          >
            <div ref="transcriptContent">
              <SituateLoading
                placement="inline"
                :pending="!!chat.state.historyLoading"
                :label="t('chat.loadingEarlierMessages')"
                class="earlier-messages-loading"
              />
              <div
                v-if="submittedReferences.length"
                class="content-references submitted-references"
                :aria-label="t('references.submitted')"
              >
                <SituateButton
                  variant="plain"
                  v-for="reference in submittedReferences"
                  :key="referenceKey(reference)"
                  type="button"
                  class="reference-open"
                  :aria-label="t('references.open', { path: reference.path })"
                  @click="openReference(reference)"
                  @mousedown.middle.prevent="
                    openReference(reference, false, true)
                  "
                >
                  <SituateIcon name="notes" />
                  <span data-localization-content="user">{{
                    reference.path
                  }}</span>
                  <span v-if="reference.kind === 'historical'">{{
                    t("references.historical")
                  }}</span>
                </SituateButton>
              </div>
              <ChatTranscript
                :key="`${workspaceScope}:${conversationId ?? ''}`"
                :messages="displayedTranscript"
                :message-offset="chat.state.messageOffset"
                :open-reference="
                  (reference, inNewTab) =>
                    openReference(reference, true, inNewTab)
                "
                @preview="questionPreview = $event"
                :questions="questions"
                :notices="chat.state.pluginNotices"
                :announcement="chat.state.pluginNoticeAnnouncement"
                :activity="chat.state.toolActivity"
                :work-blocks="chat.state.workBlocks"
                :active-work="chat.state.activeWork"
                :work-error="representedWorkError"
                :resumable-run="resumableRun"
                @resume="resumeResponse"
                @investigate="investigate"
                :running="chat.state.running"
                :scope="workspaceScope!"
              />
            </div>
          </div>
          <div
            v-if="hasHistory && chatScroll.awayFromEnd.value"
            class="chat-scroll-controls"
          >
            <div class="chat-scroll-controls-inner">
              <SituateIconButton
                class="chat-scroll-to-end"
                :label="t('chat.scrollToEnd')"
                @click="scrollToEnd"
              >
                <svg
                  viewBox="0 0 24 24"
                  width="20"
                  height="20"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.6"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <path d="M12 5v14m-6-6 6 6 6-6" />
                </svg>
              </SituateIconButton>
            </div>
          </div>
          <div
            class="chat-footer"
            :class="{
              'unsaved-conversation': chat?.state.unsaved,
              'has-question-dock': activeQuestion,
            }"
          >
            <SituateDialog
              v-if="presentedError && !unsaved && !loadError"
              :open="visible && !errorDismissed && !providerErrorWasDismissed"
              :aria-labelledby="`${titleId}-error-title`"
              :aria-describedby="`${titleId}-error-description`"
              @cancel.prevent="dismissError"
            >
              <template #header>
                <h2 :id="`${titleId}-error-title`">
                  {{
                    t(
                      accessReadError && presentedError === accessReadError
                        ? "chat.accessReadFailedTitle"
                        : providerRejected
                          ? "chat.modelProviderErrorTitle"
                          : "chat.actionFailed",
                    )
                  }}
                </h2>
              </template>
              <p :id="`${titleId}-error-description`" role="alert">
                {{
                  providerRejected
                    ? t("chat.modelProviderErrorMessage")
                    : localizeError(presentedError)
                }}
              </p>
              <template #actions>
                <slot name="error-actions" />
                <SituateButton
                  v-if="accessReadError && presentedError === accessReadError"
                  variant="primary"
                  :disabled="retryingAccess || checkingConnections"
                  @click="retryAccess"
                >
                  {{ t("localization.retry") }}
                </SituateButton>
                <SituateButton
                  variant="secondary"
                  autofocus
                  @click="dismissError"
                >
                  {{ t("settings.ai.dismiss") }}
                </SituateButton>
                <GuideLink
                  v-if="providerRejected"
                  destination="modelProviderError"
                  @opening="retainProviderErrorDismissal"
                  @opened="errorDismissed = true"
                >
                  {{ t("userGuide.openHelp") }}
                </GuideLink>
              </template>
            </SituateDialog>
            <SituateDialog
              v-if="unsaved"
              :open="visible && !saveFailureDismissed"
              :aria-labelledby="`${titleId}-save-title`"
              :aria-describedby="`${titleId}-save-description`"
              @cancel.prevent="saveFailureDismissed = true"
            >
              <template #header>
                <h2 :id="`${titleId}-save-title`">
                  {{ t("navigation.conversationNotSaved") }}
                </h2>
              </template>
              <p :id="`${titleId}-save-description`" role="alert">
                {{
                  localizeError(
                    saveRetryError ||
                      chat?.state.error ||
                      "ai.theConversationCouldNotBeSavedKeepThisWorkspace",
                  )
                }}
              </p>
              <template #actions>
                <SituateButton
                  variant="secondary"
                  autofocus
                  @click="saveFailureDismissed = true"
                >
                  {{ t("settings.ai.dismiss") }}
                </SituateButton>
                <SituateButton
                  :busy="retryingSave"
                  @click="retryConversationSave"
                >
                  {{ t("navigation.retrySavingConversation") }}
                </SituateButton>
              </template>
            </SituateDialog>
            <div v-if="unsaved && saveFailureDismissed" class="save-recovery">
              <p role="status">{{ t("navigation.conversationNotSaved") }}</p>
              <SituateButton
                variant="secondary"
                size="small"
                :busy="retryingSave"
                @click="retryConversationSave"
              >
                {{ t("navigation.retrySavingConversation") }}
              </SituateButton>
            </div>
            <ChatPending
              :messages="pending"
              :recall-disabled="chat?.state.submitting || chat?.state.recalling"
              @recall="recall"
            />
            <div
              v-if="pendingReferences.length"
              class="content-references pending-references"
              :aria-label="t('references.pending')"
            >
              <SituateButton
                variant="plain"
                v-for="reference in pendingReferences"
                :key="referenceKey(reference)"
                type="button"
                class="reference-open"
                :aria-label="t('references.open', { path: reference.path })"
                @click="openReference(reference)"
                @mousedown.middle.prevent="
                  openReference(reference, false, true)
                "
              >
                <span data-localization-content="user">{{
                  reference.path
                }}</span>
                <span v-if="reference.kind === 'historical'">{{
                  t("references.historical")
                }}</span>
              </SituateButton>
            </div>
            <ChatSystemAnnouncement
              :id="chat?.state.questionAnnouncement?.id"
              :message="chat?.state.questionAnnouncement?.prompt ?? ''"
            />
            <div v-if="chat && questionActionPending" class="question-retry">
              <p>{{ t("chatQuestion.interrupted") }}</p>
              <SituateButton
                :disabled="chat.state.questionBusy || chat.state.unsaved"
                @click="retryQuestionAction"
                >{{ t("chatQuestion.retry") }}</SituateButton
              >
            </div>
            <div
              :class="{
                'question-dock': activeQuestion,
                'question-dock--collapsed': activeQuestion && questionCollapsed,
              }"
            >
              <SituateIconButton
                v-if="activeQuestion"
                class="question-disclosure"
                icon="chevron"
                :label="
                  t(
                    questionCollapsed
                      ? 'chatQuestion.show'
                      : 'chatQuestion.collapse',
                  )
                "
                :aria-expanded="!questionCollapsed"
                :aria-controls="questionPanelId"
                @click="questionCollapsed = !questionCollapsed"
              />
              <span
                v-if="activeQuestion && questionCollapsed"
                class="question-summary"
                >{{ t("chatQuestion.pending") }}</span
              >
              <div
                v-show="!activeQuestion || !questionCollapsed"
                :id="questionPanelId"
                ref="questionBody"
                class="composer-body"
                :class="{ 'question-body': activeQuestion }"
              >
                <QuestionPrompt
                  v-if="activeQuestion"
                  :question="activeQuestion"
                  :text-id="questionTextId"
                  :enabled="
                    !chat?.state.running &&
                    !chat?.state.questionBusy &&
                    !chat?.state.unsaved &&
                    !dictationPhase
                  "
                  @answer="answerQuestion"
                  @preview="questionPreview = $event"
                />
                <ChatAccessWelcome
                  v-if="showAccessWelcome"
                  ref="accessWelcome"
                  :compact="hasHistory || !!chat?.state.draftAttachments.length"
                  :covered="
                    navigationOpen ||
                    !!notice ||
                    !!confirmation ||
                    (!!development && developmentCovered)
                  "
                  @settings="openAiSettings"
                />
                <div v-else-if="accessNotice" class="chat-access">
                  <div role="status">
                    <component
                      :is="hasHistory ? 'p' : 'h2'"
                      :id="accessNoticeId"
                    >
                      {{ accessNotice.text }}
                    </component>
                  </div>
                  <SituateButton
                    :variant="hasHistory ? 'secondary' : 'primary'"
                    @click="openAiSettings"
                  >
                    {{ t("chat.openAiSettings") }}
                  </SituateButton>
                </div>
                <SituateButton
                  v-if="accessReadError && errorDismissed"
                  class="retry-chat-access"
                  variant="secondary"
                  :disabled="retryingAccess || checkingConnections"
                  @click="retryAccess"
                >
                  {{ t("chat.retryAccess") }}
                </SituateButton>
                <ChatComposer
                  v-if="
                    chat &&
                    (chat.state.draftAttachments.length ||
                      (!showAccessWelcome && !awaitingAccess))
                  "
                  ref="composer"
                  v-model:draft="chat.state.draft"
                  :dictation-phase="dictationPhase"
                  :dictation-level="
                    dictationPhase === 'recording' ? dictationLevel : 0
                  "
                  :dictation-ready="dictation.model === 'ready'"
                  :dictation-supported="dictation.supported && !loadError"
                  :dictation-elsewhere="dictation.busy && !dictationPhase"
                  :dictation-covered="
                    navigationOpen ||
                    !!notice ||
                    !!confirmation ||
                    (!!development && developmentCovered)
                  "
                  :dictation-status="dictationStatus"
                  :dictation-shortcut="dictationShortcut"
                  @dictate="dictate"
                  @stop-dictation="stopRecording"
                  :attachments="chat.state.draftAttachments"
                  :attachment-scope="workspaceScope"
                  :attaching="chat.state.attachmentBusy"
                  :has-pending="
                    !!pending.length &&
                    !chat.state.submitting &&
                    !chat.state.recalling
                  "
                  :has-references="!!chat.state.draftReferences.length"
                  @recall="recall"
                  @attach="attach"
                  @paste-images="chat.attachPastedImages"
                  @remove-attachment="chat.removeAttachment"
                  :question="!!activeQuestion"
                  :description="
                    activeQuestion
                      ? questionTextId
                      : accessNotice && !showAccessWelcome
                        ? accessNoticeId
                        : undefined
                  "
                  :send-unavailable-reason="accessNotice?.text"
                  :connected="
                    !showAccessWelcome && chat.state.status?.available
                  "
                  :allow-early-send="canSendBeforeAccessCheck"
                  :model-selected="
                    !!chat.state.status?.selectedModel &&
                    !chat.state.status?.modelError
                  "
                  :running="chat.state.running"
                  :busy="
                    !!loadError ||
                    chat.state.questionBusy ||
                    chat.state.submitting ||
                    chat.state.recalling ||
                    !!chat.state.switchingMode ||
                    !!questionActionPending ||
                    (activeQuestion && chat.state.running) ||
                    chat.state.selectingModel ||
                    chat.state.selectionUncertain ||
                    chat.state.unsaved ||
                    (!activeQuestion &&
                      (settings?.state.saving ||
                        (!!settings?.state.error && !canSendBeforeAccessCheck)))
                  "
                  @send="sendMessage"
                  @stop="chat.abort"
                >
                  <template #references>
                    <li
                      v-for="reference in chat.state.draftReferences"
                      :key="referenceKey(reference)"
                      class="draft-attachment"
                    >
                      <SituateButton
                        variant="plain"
                        type="button"
                        class="reference-open"
                        :aria-label="
                          t('references.open', {
                            path: referenceLabel(reference.path),
                          })
                        "
                        @click="openReference(reference, true)"
                        @mousedown.middle.prevent="
                          openReference(reference, true, true)
                        "
                      >
                        <ChatAttachmentPreview
                          :scope="workspaceScope"
                          :enabled="mayHaveImagePreview(reference.path)"
                          :target="{ kind: 'reference', reference }"
                          :name="
                            referenceLabel(reference.path).split('/').at(-1) ??
                            reference.path
                          "
                        >
                          <span class="draft-file">
                            <SituateIcon name="notes" />
                            <span data-localization-content="user">{{
                              referenceLabel(reference.path)
                            }}</span>
                            <span v-if="reference.kind === 'historical'">{{
                              t("references.historical")
                            }}</span>
                          </span>
                        </ChatAttachmentPreview>
                      </SituateButton>
                      <SituateIconButton
                        class="remove-attachment"
                        icon="close"
                        :label="
                          t('references.remove', {
                            path: referenceLabel(reference.path),
                          })
                        "
                        @click="removeReference(reference)"
                      />
                    </li>
                  </template>
                  <template #model
                    ><ChatModelPicker
                      v-if="showModel"
                      :workspace-scope="workspaceScope"
                      :status="chat.state.status"
                      :saving="chat.state.selectingModel"
                      :running="chat.state.running"
                      :unsaved="chat.state.unsaved"
                      :load-error="!chat.state.status && !!chat.state.error"
                      :select-model="chat.selectModel"
                      :select-thinking="chat.selectThinking"
                      :selection-error="chat.state.selectionError"
                      :selection-uncertain="chat.state.selectionUncertain"
                      @focus-draft="composer?.focus()"
                      @catalog-refreshed="chat.reconcileCatalog"
                      @retry="chat.refresh"
                    />
                  </template>
                  <template #context>
                    <ContextMeter
                      v-if="
                        settings?.state.settings?.showContextUsage &&
                        aiStatus?.selectedModel &&
                        aiStatus.available
                      "
                      :status="aiStatus"
                      :reading="chat.state.contextUsage"
                      :running="chat.state.running"
                    />
                  </template>
                  <template #activity
                    ><ChatActivity
                      v-if="chat.state.running"
                      :comment="chat.state.activityComment"
                      :starting="chat.state.submitting && !!chat.state.outgoing"
                      :compaction-part="chat.state.compactionPart"
                      :suspended="
                        navigationOpen || (!!development && developmentCovered)
                      "
                  /></template>
                </ChatComposer>
                <ChatComposer v-else-if="!chat" />
              </div>
            </div>
          </div>
        </div>
      </div>
    </component>
    <ErrorDialog
      :open="visible && !!firstStepsError"
      :message="firstStepsError ? localizeError(firstStepsError) : ''"
      @dismiss="firstStepsError = undefined"
    />
    <SituateDialog
      v-if="questionPreview"
      class="question-preview-dialog"
      :open="visible"
      :aria-labelledby="previewTitleId"
      @cancel.prevent="questionPreview = undefined"
    >
      <template #header
        ><h2 :id="previewTitleId" data-localization-content="external">
          {{ questionPreview.title }}
        </h2></template
      >
      <div
        class="question-preview-content"
        data-dialog-document
        tabindex="0"
        role="region"
        :aria-labelledby="previewTitleId"
      >
        <p
          v-if="questionPreview.summary"
          class="question-preview-summary"
          data-localization-content="external"
        >
          {{ questionPreview.summary }}
        </p>
        <ChatMarkdown :content="questionPreview.text" :final="true" />
      </div>
      <template #actions
        ><SituateButton
          variant="secondary"
          autofocus
          @click="questionPreview = undefined"
          >{{ t("settings.ai.dismiss") }}</SituateButton
        ></template
      >
    </SituateDialog>
    <DictationNotice
      v-if="
        notice &&
        noticePresentation === noticeId &&
        !confirmation &&
        !navigationOpen
      "
      :notice="notice"
      @dismiss="dismissNotice"
      @settings="
        dismissNotice();
        dictationSettingsRequested++;
      "
    />
  </component>
</template>

<style scoped>
.chat-load-error {
  margin-block-start: var(--chat-corner-clearance, 0px);
  padding: var(--situate-space-4);
  flex: none;
}
.question-preview-dialog {
  width: min(760px, calc(100% - 36px));
}
.question-preview-dialog[open] {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.question-preview-content {
  overflow: auto;
  min-height: 0;
}
.question-preview-content:focus:where(
    html:not([data-input-modality="pointer"]) *
  ) {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: -3px;
}
.question-preview-summary {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.chat-pane .chat-footer.has-question-dock {
  flex: 0 1 auto;
  display: flex;
  flex-direction: column;
  max-height: 70%;
  min-height: 0;
}
.question-dock {
  position: relative;
  flex: 1 1 auto;
  margin: 0 auto;
  display: flex;
  flex-direction: column;
  min-height: 0;
  width: 100%;
  padding: var(--situate-space-5);
  border: 1px solid
    color-mix(
      in srgb,
      var(--situate-accent-strong, var(--situate-violet-deep)) 18%,
      var(--situate-line)
    );
  border-radius: var(--situate-radius-dialog);
  background: linear-gradient(
    135deg,
    color-mix(
      in srgb,
      var(--situate-accent-soft, var(--situate-lilac)) 55%,
      var(--situate-surface)
    ),
    var(--situate-surface) 85%
  );
  box-shadow: 0 4px 20px color-mix(in srgb, var(--situate-ink) 5%, transparent);
}
.composer-body {
  display: contents;
}
.question-body {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
}
.question-disclosure {
  position: absolute;
  inset-block-start: 10px;
  inset-inline-end: 10px;
  z-index: 1;
}
.question-body :deep(.question-heading) {
  padding-inline-end: 44px;
}
.question-dock--collapsed {
  min-height: 66px;
  justify-content: center;
}
.question-dock--collapsed .question-disclosure :deep(svg) {
  transform: rotate(180deg);
}
.question-summary {
  padding-inline-end: 44px;
  font-size: var(--situate-text-caption);
  color: var(--situate-muted);
}
.question-dock :deep(.chat-composer) {
  flex-shrink: 0;
  margin-top: var(--situate-space-4);
}
@container (max-width: 540px) {
  .question-dock {
    padding: var(--situate-space-4);
  }
}
@media (max-height: 480px) {
  .question-body {
    overflow-y: auto;
    scrollbar-gutter: stable;
  }
  .question-body :deep(.question-prompt) {
    flex: 0 0 auto;
    overflow: visible;
  }
}
@media (max-height: 700px) {
  .has-history .transcript-scroll {
    padding-block: var(--situate-space-2);
  }
  .chat-pane .chat-footer.has-question-dock {
    max-height: 100%;
  }
  .question-dock {
    padding: var(--situate-space-3);
    border-radius: var(--situate-radius-note);
  }
  .question-dock :deep(.chat-composer) {
    margin-top: var(--situate-space-2);
  }
}

.chat-pane {
  container-type: inline-size;
  height: 100%;
  overflow: hidden;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  background: var(--situate-surface);
}
.chat-body {
  position: relative;
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
}
.regular-chat-actions {
  position: absolute;
  z-index: 2;
  inset-block-start: var(--situate-space-2);
  inset-inline-end: var(--situate-space-2);
}
.empty-chat:not(.has-history),
.transcript-scroll {
  margin-block-start: var(--chat-corner-clearance, 0px);
}
.chat-load-error ~ .empty-chat {
  --chat-corner-clearance: 0px;
}
.development-chat {
  background: transparent;
}
.development-chat .transcript-scroll {
  padding: var(--situate-space-8) var(--situate-space-8) 40px;
}
.development-chat .transcript-scroll :deep(.messages) {
  max-width: 688px;
}
.development-chat.has-history:not(.has-access-welcome) .chat-footer {
  max-width: 744px;
  padding: 12px 28px
    max(22px, var(--app-safe-area-bottom, env(safe-area-inset-bottom, 0px)));
}
.content-references {
  display: flex;
  flex-wrap: wrap;
  gap: var(--situate-space-1-5);
  margin-block: var(--situate-space-2);
}
.content-references button,
.inherit-model {
  min-height: 44px;
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
  color: var(--situate-ink);
  font: inherit;
  font-size: var(--situate-text-caption);
  padding: var(--situate-space-1-5) var(--situate-space-2-5);
}
.reference-open {
  display: inline-flex;
  flex-wrap: wrap;
  gap: var(--situate-space-1-5);
  align-items: center;
  overflow-wrap: anywhere;
  min-width: 0;
}
.content-references .reference-open {
  background: var(--situate-content-wash, var(--situate-paper));
}
.submitted-references .reference-open {
  background: var(--situate-content-tint, var(--situate-paper));
}
.reference-open :deep(svg) {
  flex: none;
  width: 16px;
  height: 16px;
}
.content-references
  button:focus:where(html:not([data-input-modality="pointer"]) *),
.inherit-model:focus:where(html:not([data-input-modality="pointer"]) *) {
  outline: 2px solid var(--situate-accent-strong, var(--situate-cobalt));
  outline-offset: var(--situate-focus-offset);
}
.inherit-model:disabled {
  opacity: 0.55;
}
.unsaved-conversation .inherit-model {
  align-self: flex-start;
}
.unsaved-conversation :deep(.model-picker) {
  flex-wrap: wrap;
}
.save-recovery {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-3);
  margin-bottom: var(--situate-space-3);
}
.save-recovery p {
  margin: 0;
  font-size: var(--situate-text-small);
}
.pane-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-shrink: 0;
  gap: var(--situate-space-4);
  min-height: 80px;
  padding: max(16px, env(safe-area-inset-top, 0px)) 24px 16px 30px;
  border-bottom: 1px solid var(--situate-line);
}
.pane-heading {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2-5);
  min-width: 0;
}
.chat-icon {
  color: var(--situate-muted);
}
h1 {
  margin: 0;
  font-size: var(--situate-text-small);
  font-weight: 600;
  overflow-wrap: anywhere;
}
h1:focus:where(html:not([data-input-modality="pointer"]) *) {
  outline: var(--situate-stroke-focus) solid
    var(--situate-accent-strong, var(--situate-cobalt));
  outline-offset: var(--situate-focus-offset);
}
.pane-tools {
  display: flex;
  gap: var(--situate-space-1);
  flex-shrink: 0;
}
.pane-tools button {
  min-height: 44px;
  border: 0;
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
  color: var(--situate-ink);
  padding: var(--situate-space-2);
}
.open-navigation {
  display: none;
}
.open-navigation.navigation-visible {
  display: inline-grid;
}
.empty-chat {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 38px;
}
.welcome {
  width: 100%;
  max-width: 640px;
  flex: 0 0 auto;
  margin: auto;
  padding-bottom: 56px;
}
.has-first-steps .welcome {
  display: flex;
  flex: 0 1 auto;
  flex-direction: column;
  min-height: 0;
  max-height: 100%;
  padding-block-end: 0;
}
.first-steps-scroll {
  min-height: 0;
  overflow-y: auto;
  overscroll-behavior: contain;
}
.has-first-steps .chat-footer {
  flex: none;
}
.has-history {
  padding: 0;
  overflow: hidden;
}
.has-history .welcome {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  max-width: none;
  margin: 0;
  padding: 0;
}
.transcript-scroll {
  overflow-anchor: none;
  position: relative;
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: var(--situate-space-7) 38px;
}
.transcript-scroll :deep(.messages) {
  max-width: 640px;
  margin-inline: auto;
}
.has-history .transcript-scroll.transcript-scroll--has-earlier {
  padding-block-start: 0;
}
.transcript-scroll--has-earlier .earlier-messages-loading {
  /* Reserve the top inset before the delayed status appears. */
  min-block-size: var(--situate-space-12);
}
.transcript-scroll .earlier-messages-loading[data-pending] {
  align-items: center;
  justify-content: center;
  padding-block: var(--situate-space-1);
  font-size: var(--situate-text-caption);
  text-align: center;
}
.chat-scroll-controls {
  position: relative;
  flex: none;
  height: 0;
  z-index: 1;
  pointer-events: none;
}
@media (forced-colors: none) {
  .transcript-scroll--faded {
    /* The second layer keeps the 8px scrollbar outside the fade. */
    -webkit-mask-image:
      linear-gradient(to bottom, #000 calc(100% - 72px), transparent),
      linear-gradient(to left, #000 8px, transparent 8px);
    mask-image:
      linear-gradient(to bottom, #000 calc(100% - 72px), transparent),
      linear-gradient(to left, #000 8px, transparent 8px);
    mask-mode: alpha;
  }
}
.chat-scroll-controls-inner {
  position: relative;
  max-width: 716px;
  margin-inline: auto;
}
.chat-scroll-to-end {
  position: absolute;
  inset-inline-end: 38px;
  inset-block-start: -52px;
  width: 44px;
  height: 44px;
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-pill);
  background: var(--situate-surface);
  color: var(--situate-ink);
  box-shadow: 0 1px 4px color-mix(in srgb, var(--situate-ink) 8%, transparent);
  pointer-events: auto;
}
.development-chat .chat-scroll-controls-inner {
  max-width: 744px;
}
.development-chat .chat-scroll-to-end {
  inset-inline-end: 28px;
}
.chat-access {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--situate-space-4);
  margin-block-end: var(--situate-space-6);
  text-align: center;
}
.chat-access :is(h2, p) {
  margin: 0;
}
.chat-access h2 {
  font-size: clamp(1.35rem, 4cqi, 1.85rem);
}
.has-history .chat-access {
  flex-flow: row wrap;
  justify-content: space-between;
  gap: var(--situate-space-2) var(--situate-space-4);
  margin-block-end: var(--situate-space-2);
  text-align: start;
}
.retry-chat-access {
  margin-block-end: var(--situate-space-2);
}
.has-history .chat-footer {
  flex: none;
  width: 100%;
  max-width: 716px;
  margin-inline: auto;
  padding: 0 38px max(12px, env(safe-area-inset-bottom, 0px));
}
@media not all and (min-width: 1184px) {
  .open-navigation {
    display: inline-grid;
  }
  .chat-icon {
    display: none;
  }
  .pane-header {
    min-height: 64px;
    padding: max(8px, env(safe-area-inset-top, 0px)) 16px 8px;
    background: var(--app-themed-paper, var(--situate-surface));
  }
  .welcome {
    padding-bottom: 0;
  }
}
@container (max-width: 520px) {
  .has-history {
    padding: 0 !important;
  }
  .transcript-scroll {
    padding: var(--situate-space-5);
  }
  .has-history .chat-footer {
    padding-inline: var(--situate-space-5);
  }
  .chat-scroll-to-end {
    inset-inline-end: 20px;
  }
  .empty-chat {
    padding: var(--situate-space-6);
  }
}
.mobile-workspace .empty-chat:not(.has-history) .welcome {
  display: flex;
  flex: 1;
  flex-direction: column;
  min-height: 0;
  padding-bottom: 0;
}
.mobile-workspace .welcome > .greeting {
  margin-block: auto;
  overflow-y: auto;
}
.mobile-workspace .empty-chat:not(.has-history) .chat-footer {
  flex: none;
}
.mobile-workspace .welcome:not(:has(> .greeting)) > .chat-footer {
  margin-top: auto;
}
.mobile-workspace .empty-chat:not(.has-history) {
  padding-bottom: var(--chat-bottom-gap);
}
.mobile-workspace .empty-chat.has-history .chat-footer {
  padding-bottom: var(--chat-bottom-gap);
}
@container development (max-width: 540px) {
  .development-chat .transcript-scroll {
    padding: var(--situate-space-6) var(--situate-space-4-5);
  }
  .development-chat.has-history:not(.has-access-welcome) .chat-footer {
    padding: var(--situate-space-2-5) var(--situate-space-4)
      var(--situate-space-4);
  }
  .development-chat .chat-scroll-to-end {
    inset-inline-end: 16px;
  }
}
@container (max-width: 359px) {
  .empty-chat {
    padding: var(--situate-space-5);
  }
  .pane-header {
    padding-inline: var(--situate-space-2);
    gap: var(--situate-space-2);
  }
}
@media (max-height: 480px) {
  .has-history {
    overflow-y: auto;
  }
  .has-history .welcome {
    flex: 0 0 auto;
  }
  .has-history .transcript-scroll {
    flex: none;
    max-height: 35vh;
  }
  .has-history .chat-footer {
    padding-bottom: var(--situate-space-3);
  }
  .empty-chat {
    padding-block: var(--situate-space-3);
  }
  .welcome {
    padding-bottom: 0;
  }
}
</style>
