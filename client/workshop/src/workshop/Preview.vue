<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  provide,
  shallowRef,
  shallowReactive,
  ref,
  watch,
} from "vue";
import { isTauri } from "@tauri-apps/api/core";
import { SituateButton, SituateIcon, SituateIconButton } from "../ui";
import ConversationSetup from "../onboarding/ConversationSetup.vue";
import FirstDaySetup from "../onboarding/FirstDaySetup.vue";
import FirstSteps from "../onboarding/FirstSteps.vue";
import GuideOverlay, { type GuideStep } from "../ui/GuideOverlay.vue";
import {
  availableFirstSteps,
  workingMethodFile,
  workingMethodName,
  type FirstDayAction,
} from "../onboarding/first-day";
import firstStepsCopy from "../localization/en.first-steps.json";
import firstDayCopy from "../localization/en.first-day.json";
import setupConversationCopy from "../localization/en.setup-conversation.json";
import AuthCallbackView from "../auth-callback/AuthCallbackView.vue";
import RecoveryView from "../error-recovery/RecoveryView.vue";
import TripView from "../duo-trip/TripView.vue";
import ComponentLibraryView from "../component-library/ComponentLibraryView.vue";
import AppSurface from "../components/AppSurface.vue";
import FirstEntry from "../workspaces/FirstEntry.vue";
import WorkspaceActionStatus from "../workspaces/WorkspaceActionStatus.vue";
import FirstSetup from "../workspaces/FirstSetup.vue";
import { finaleTiming } from "../workspaces/setup-journey/finale/score";
import FileEditorView from "../editor/FileEditorView.vue";
import DocumentsView from "../documents/DocumentsView.vue";
import { c as documentContent } from "../documents/content";
import AiView from "../ai/AiView.vue";
import OnboardingView from "../onboarding/OnboardingView.vue";
import { guided, hasImport } from "../onboarding/model";
import ImportStatus from "../onboarding/ImportStatus.vue";
import { f as onboardingFlow } from "../onboarding/flow-content";
import { selectFile } from "../editor/model";
import SettingsView from "../settings/SettingsView.vue";
import type { WorkspaceDocument } from "../settings/model";
import IncidentIndicator from "../settings/IncidentIndicator.vue";
import {
  isDiagnosticsScenario,
  type DiagnosticsAction,
} from "../settings/diagnostics";
import GuideView from "../user-guide/GuideView.vue";
import type { GuideTarget } from "../user-guide/manual";
import WorkspaceSettingsPane from "./WorkspaceSettingsPane.vue";
import {
  settingsDestination,
  syncPaneAddress,
} from "../synchronization/pane-navigation";
import SynchronizationView from "../synchronization/SynchronizationView.vue";
import synchronizationCopy from "../localization/en.synchronization.json";
import SyncLifecycleDialogs from "../synchronization/SyncLifecycleDialogs.vue";
import SyncApprovalDevice from "../synchronization/SyncApprovalDevice.vue";
import type { SyncIndicatorState } from "../synchronization/indicator";
import {
  isSynchronizationScenario,
  linkedRemote,
  syncedWorkspaces,
  type SyncMode,
} from "../synchronization/model";
import { accentStyle, contentAccentStyle } from "../settings/accents";
import ChatModelPicker from "../settings/ChatModelPicker.vue";
import ChatView from "../chat/ChatView.vue";
import { chatModeSessions } from "../chat/mode-sessions";
import type { PluginState } from "../plugins/model";
import DictationView from "../dictation/DictationView.vue";
import DictationDialog from "../dictation/DictationDialog.vue";
import { copy as dictationCopy } from "../dictation/content";
import QueueView from "../chat-queue/QueueView.vue";
import TabsView from "../tabs/TabsView.vue";
import PaneBody from "../tabs/PaneBody.vue";
import ConversationBody from "../tabs/ConversationBody.vue";
import { activeTab, conversationId, currentView } from "../tabs/model";
import tabCopy from "../localization/en.tabs.json";
import NavigationView from "../navigation/NavigationView.vue";
import NavigationSidebar from "../navigation/NavigationSidebar.vue";
import PreviewEnvironment from "./platform/PreviewEnvironment.vue";
import { duoShortcut } from "./platform/duo";
import { targetSize, type ViewSize } from "./platform/model";
import { useVisualViewport } from "../use-visual-viewport";
import type { RunAction } from "../workspaces/api";
import { workspaceFormServices } from "../workspaces/form-services";
import { reduceSimulation, type Command, type Simulation } from "./simulation";
import { currentScreen } from "./screen-controls";
import { connect, viewport, type Transport } from "./transport";
import PluginView from "../plugins/PluginView.vue";
import ScheduledActivity from "../plugins/ScheduledActivity.vue";
import {
  activityCopy,
  activityCurrentDevice,
  activityToday,
  isRunningHere,
  type PluginSchedule,
} from "../plugins/scheduled-activity";
import PluginDevelopment from "../plugins/PluginDevelopment.vue";
import ChatModeAction from "../plugins/ChatModeAction.vue";
import { c as pluginCopy } from "../plugins/content";
import {
  clonePluginState,
  developmentWorking,
  openPluginScreen,
  switchChatMode,
} from "../plugins/model";
import SituateErrorScreen from "../ui/SituateErrorScreen.vue";
import UpdateNotice from "../updates/UpdateNotice.vue";
import UpdateDialogs from "../updates/UpdateDialogs.vue";
import type { UpdateAction } from "../updates/model";
import PluginSidebar from "../plugins/PluginSidebar.vue";

defineOptions({ name: "WorkshopPreview" });
const topicsView = ref<InstanceType<typeof TabsView>>();
const initialMove = ref(false);
function navigateTopics() {
  dispatch({ type: "feature", feature: "tabs" });
  void nextTick(() => topicsView.value?.focusPaneHeader());
}
useVisualViewport();
const state = shallowRef<Simulation | null>(null);
const sceneContent = ref<HTMLElement>();
const guide = shallowRef<GuideTarget>();
let guideTrigger: HTMLElement | undefined;
watch([() => state.value?.epoch, () => state.value?.scenario], () => {
  guide.value =
    state.value?.scenario === "settings-user-guide" ? {} : undefined;
  guideTrigger = undefined;
});
function openGuide(target: GuideTarget, event: MouseEvent) {
  guideTrigger =
    event.currentTarget instanceof HTMLElement
      ? event.currentTarget
      : undefined;
  guide.value = target;
}
async function closeGuide() {
  const trigger = guideTrigger;
  guideTrigger = undefined;
  guide.value = undefined;
  await nextTick();
  (trigger?.isConnected
    ? trigger
    : sceneContent.value?.querySelector<HTMLElement>("[data-open-user-guide]")
  )?.focus({ preventScroll: true });
}
const modeSessions = shallowReactive(new Map<string, PluginState>());
watch(
  () => state.value?.epoch,
  () => modeSessions.clear(),
  { flush: "sync" },
);
const sessionId = (id: string) =>
  `${state.value?.snapshot.current?.id ?? ""}/${id}`;
provide(chatModeSessions, {
  get: (id) => modeSessions.get(sessionId(id)),
  set: (id, session) => modeSessions.set(sessionId(id), session),
});
const modeConversation = computed(() =>
  state.value?.scenario.startsWith("plugins-mode-")
    ? state.value.plugins.developments.find((item) => item.modeSwitch)
    : undefined,
);
const chatMode = computed(() => modeConversation.value?.modeSwitch);
const modeWorking = computed(
  () => !!modeConversation.value && developmentWorking(modeConversation.value),
);
const unlistedConversationId = computed(() => {
  const chat = modeConversation.value;
  return chat && !chat.messages.length && !chat.modeSwitch?.chatTurns.length
    ? chat.id
    : undefined;
});
function toggleChatMode() {
  const current = state.value;
  const chat = modeConversation.value;
  const mode = chatMode.value;
  if (!current || !chat || !mode || modeWorking.value) return;
  const plugins = clonePluginState(current.plugins);
  plugins.developmentId = chat.id;
  switchChatMode(plugins, mode.active === "chat" ? "development" : "chat");
  dispatch({ type: "plugins", state: plugins });
}
const firstDayWorkspace = computed(() => {
  const day = state.value?.firstDay;
  return day?.workspaceId &&
    day.workspaceId === state.value?.snapshot.current?.id
    ? day
    : undefined;
});
const tabScenario = computed(() => {
  if (firstDayWorkspace.value || state.value?.settings.workspaceDocuments)
    return true;
  const scenario = state.value?.scenario;
  return (
    !!scenario &&
    (scenario.startsWith("tabs-") ||
      scenario.startsWith("plugins-mode-") ||
      scenario.startsWith("plugins-activity"))
  );
});
function changeSchedule(schedule: PluginSchedule) {
  if (!state.value) return;
  const plugins = clonePluginState(state.value.plugins);
  plugins.schedules = plugins.schedules.map((item) =>
    item.id === schedule.id ? schedule : item,
  );
  dispatch({ type: "plugins", state: plugins });
}
function startScheduleRun(id: string) {
  const current = state.value;
  const schedule = current?.plugins.schedules.find((item) => item.id === id);
  const plugin = current?.plugins.plugins.find(
    (item) => item.id === schedule?.plugin,
  );
  if (
    !current ||
    !schedule ||
    !plugin?.enabled ||
    plugin.blocked ||
    schedule.once ||
    !schedule.devices.includes(activityCurrentDevice)
  ) {
    return activityCopy.startUnavailable;
  }
  if (isRunningHere(schedule)) return activityCopy.alreadyRunning;
  if (current.scenario === "plugins-activity-start-rejected")
    return activityCopy.startRejected;
  changeSchedule({
    ...schedule,
    runs: [
      {
        at: `${activityToday}T12:00:00Z`,
        device: activityCurrentDevice,
        status: "running",
        manual: { id: crypto.randomUUID(), finishAt: Date.now() + 2000 },
      },
      ...schedule.runs,
    ],
  });
}
const nextRunCompletion = computed(() =>
  Math.min(
    Infinity,
    ...(state.value?.plugins.schedules ?? []).flatMap(({ runs }) =>
      runs.map((run) => run.manual?.finishAt ?? Infinity),
    ),
  ),
);
watch(nextRunCompletion, (deadline, _, onCleanup) => {
  if (!Number.isFinite(deadline)) return;
  const timeout = setTimeout(
    () => {
      const current = state.value;
      if (!current) return;
      const status =
        current.scenario === "plugins-activity-outcome-unknown"
          ? "unknown"
          : "completed";
      const plugins = clonePluginState(current.plugins);
      for (const schedule of plugins.schedules) {
        schedule.runs = schedule.runs.map((run) =>
          run.manual?.finishAt !== undefined && run.manual.finishAt <= deadline
            ? { ...run, status, manual: { id: run.manual.id } }
            : run,
        );
      }
      dispatch({ type: "plugins", state: plugins });
    },
    Math.max(0, deadline - Date.now()),
  );
  onCleanup(() => clearTimeout(timeout));
});
function openPluginAccess(id: string) {
  if (!state.value) return;
  const plugins = clonePluginState(state.value.plugins);
  plugins.selected = id;
  plugins.connectionError = "";
  openPluginScreen(plugins, "detail");
  dispatch({ type: "plugins", state: plugins });
  dispatch({ type: "feature", feature: "plugins" });
}
const synchronizationAvailable = computed(() =>
  isSynchronizationScenario(state.value?.scenario),
);
const paneSettingsActive = computed(() => {
  const pane = state.value && syncPaneAddress(state.value.tabs);
  return (
    synchronizationAvailable.value &&
    state.value?.feature === "tabs" &&
    !!pane &&
    !!settingsDestination(pane.target)
  );
});
const topicsNavigation = computed(
  () => synchronizationAvailable.value || tabScenario.value,
);
function openWorkspaceSettings() {
  if (synchronizationAvailable.value)
    dispatch({ type: "tabs", action: { type: "navigate", view: "settings" } });
  else dispatch({ type: "feature", feature: "settings" });
}
function openWorkspaceView(view: "files" | "documents") {
  if (synchronizationAvailable.value)
    dispatch({ type: "tabs", action: { type: "navigate", view } });
  else
    dispatch({
      type: "feature",
      feature: view === "files" ? "editor" : "documents",
    });
}
const approvalDeviceVisible = computed(
  () => !!state.value?.synchronization?.approvalDevice,
);
const standaloneSynchronization = computed(
  () =>
    !!state.value?.synchronization &&
    state.value.synchronization.mode !== "settings",
);
const workspaceSyncStatus = computed<SyncIndicatorState | undefined>(() => {
  const current = state.value;
  const id = current?.snapshot.current?.id;
  if (!current || !id || !synchronizationAvailable.value) return undefined;
  const item = linkedRemote(current.sync, id);
  if (!item) {
    const unavailable = current.sync.unavailableBindings[id];
    return unavailable && !unavailable.localOnly
      ? {
          status: "connection-unavailable",
          lastSyncedAt: unavailable.lastSyncedAt,
        }
      : undefined;
  }
  const signedIn = current.sync.accounts.includes(item.account);
  return {
    status: signedIn ? (current.sync.statuses[id] ?? "idle") : "signed-out",
    lastSyncedAt: current.sync.lastSyncedAt[id],
    upload: signedIn ? item.upload : undefined,
  };
});
function reviewWorkspaceSync() {
  const status = workspaceSyncStatus.value?.status;
  if (status === "conflict")
    dispatch({
      type: "tabs",
      action: { type: "navigate", view: "settings:synchronization/conflicts" },
    });
  else if (status === "limit") dispatch({ type: "sync-review-limit" });
  else dispatch({ type: "sync-open", mode: "settings" });
}
const requesterWorkspaceStep = computed(() => {
  const page = state.value?.synchronization;
  return (
    page?.mode === "bring" &&
    !!page.remoteId &&
    page.step !== "downloading" &&
    page.step !== "overview"
  );
});
const managedWorkspace = computed(() => {
  const page = state.value?.synchronization;
  if (!state.value || page?.mode !== "manage" || page.step !== "next")
    return undefined;
  return syncedWorkspaces(state.value.sync, page.account).find(
    ({ id }) => id === page.remoteId,
  );
});
const managementDetail = computed(
  () =>
    !!managedWorkspace.value ||
    (state.value?.synchronization?.mode === "manage" &&
      state.value.synchronization.step === "account-settings"),
);
const synchronizationTitle = ref<HTMLElement>();
watch(managedWorkspace, (workspace, previous) => {
  if (workspace && workspace.id !== previous?.id)
    void nextTick(() => synchronizationTitle.value?.focus());
});
let synchronizationOrigin: HTMLElement | null = null;
function openSynchronization(
  mode: Exclude<SyncMode, "settings">,
  trigger: HTMLElement,
): void {
  synchronizationOrigin = trigger;
  dispatch({ type: "sync-open", mode });
  void nextTick(() => synchronizationTitle.value?.focus());
}
const workspaceDestination = ref<HTMLElement>();
function chooseSyncClose(choice: "wait" | "close" | "cancel"): void {
  dispatch({ type: "sync-close-choice", choice });
  if (choice !== "cancel") return;
  void nextTick(() => {
    const buttons =
      workspaceDestination.value?.querySelectorAll<HTMLButtonElement>(
        ".workspace-menu, .workspace-navigation-button",
      );
    [...(buttons ?? [])]
      .find((button) => button.getClientRects().length)
      ?.focus();
  });
}

function closeSynchronization(): void {
  const page = state.value?.synchronization;
  if (page?.mode === "account" && page.step !== "account-settings") {
    dispatch({ type: "sync-action", action: { type: "cancel-setup" } });
    return;
  }
  if (requesterWorkspaceStep.value || managementDetail.value) {
    dispatch({ type: "sync-action", action: { type: "back" } });
    return;
  }
  dispatch({ type: "sync-close" });
  void nextTick(() => {
    synchronizationOrigin?.focus();
    synchronizationOrigin = null;
  });
}
const usesWorkspaceAccent = computed(() => {
  const current = state.value;
  return (
    !!current?.snapshot.current &&
    !current.entryVisible &&
    current.feature !== "ai" &&
    !standaloneSynchronization.value
  );
});
const onboardingSession = computed(
  () =>
    !!state.value &&
    !state.value.firstDay &&
    (state.value.firstEntry.created ||
      state.value.scenario.startsWith("onboarding-")),
);
const finaleTime = ref(0);
const firstDayHandoff = computed(() => {
  const finale = firstDayWorkspace.value?.finale;
  return finale?.status === "playing" ? finale : undefined;
});
const finaleActive = computed(
  () =>
    !!firstDayHandoff.value ||
    (state.value?.feature === "onboarding" &&
      state.value.onboarding.finale.status === "playing"),
);
const finale = computed(() => finaleTiming(finaleTime.value));
const onboardingChat = ref<InstanceType<typeof ChatView>>();
const firstDayStep = computed(() => {
  if (firstDayHandoff.value) return 3;
  const s = state.value;
  if (!s?.firstDay || s.firstDay.workspaceId) return undefined;
  if (
    s.feature === "first-day" ||
    (s.firstEntry.step === "paused" && s.firstEntry.resume === "working")
  )
    return s.firstDay.stage === "brief" ? 3 : 2;
  return undefined;
});
const firstSteps = computed(() =>
  firstDayWorkspace.value ? availableFirstSteps(firstDayWorkspace.value) : [],
);
watch(
  () => firstDayWorkspace.value?.finale.status,
  (status, previous) => {
    if (status === "playing") finaleTime.value = 0;
    if (previous !== "playing" || status !== "done" || !state.value) return;
    const pane = activeTab(state.value.tabs)?.active;
    if (pane) void nextTick(() => focusFirstDayPane(pane, ".first-steps h2"));
  },
);
const methodCopy = firstStepsCopy.workingMethod;
const showTeachMethod = computed(
  () =>
    !!firstDayWorkspace.value &&
    !firstDayWorkspace.value.hideFirstSteps &&
    !firstDayWorkspace.value.methodConversation,
);
const methodStep = computed(() => firstDayWorkspace.value?.workingMethod);
const methodPlaceholder = workingMethodFile();
const fileAnchor = `[data-file-key="${workingMethodName}"]`;
const methodGuide = computed<GuideStep | undefined>(() => {
  switch (methodStep.value) {
    case "intro":
      return {
        id: "intro",
        anchors: [],
        title: methodCopy.introTitle,
        text: methodCopy.introHint,
        progress: methodCopy.progress.replace("{step}", "1"),
        action: methodCopy.introAction,
      };
    case "files":
      return {
        id: "files",
        anchors: [
          { selector: '[data-guide-anchor="files"]' },
          {
            selector: '[data-guide-anchor="workspace-navigation"]',
            title: methodCopy.navigationTitle,
            text: methodCopy.navigationHint,
          },
        ],
        title: methodCopy.filesTitle,
        text: methodCopy.filesHint,
        progress: methodCopy.progress.replace("{step}", "2"),
      };
    case "find":
      return {
        id: "find",
        anchors: [{ selector: fileAnchor }],
        title: methodCopy.findTitle,
        text: methodCopy.findHint,
        progress: methodCopy.progress.replace("{step}", "3"),
      };
    case "document":
      return {
        id: "document",
        anchors: [{ selector: `[data-document-key="${workingMethodName}"]` }],
        title: methodCopy.documentTitle,
        text: methodCopy.documentHint,
        progress: methodCopy.progress.replace("{step}", "4"),
        action: methodCopy.draftButton,
      };
    default:
      return undefined;
  }
});
function showFirstSteps(id: string) {
  return (
    (firstSteps.value.length > 0 || showTeachMethod.value) &&
    id !== firstDayWorkspace.value?.methodConversation &&
    !Object.values(firstDayWorkspace.value?.started ?? {}).includes(id)
  );
}
function focusVisible(selector: string) {
  const modal = sceneContent.value?.querySelector("dialog:modal");
  const elements = (modal ?? sceneContent.value)?.querySelectorAll<HTMLElement>(
    selector,
  );
  for (const element of elements ?? []) {
    if (
      element.getClientRects().length &&
      !element.closest("dialog:not([open])")
    ) {
      element.focus();
      break;
    }
  }
}
function openFiles(closeNavigation: () => void) {
  const guided = methodStep.value === "files";
  if (guided) firstDayAction({ type: "find-method" });
  else openWorkspaceView("files");
  closeNavigation();
}
function closeWorkingMethod() {
  const phase = methodStep.value;
  firstDayAction({ type: "close-method" });
  void nextTick(() =>
    focusVisible(
      phase === "intro" || phase === "files"
        ? '[data-teach-method], dialog[open] [data-guide-anchor="files"]'
        : phase === "find"
          ? ".file-filter"
          : "[data-file-title]",
    ),
  );
}
function advanceWorkingMethod() {
  if (methodStep.value === "intro") {
    firstDayAction({ type: "show-method-files" });
    return;
  }
  firstDayAction({ type: "draft-method" });
  const view = state.value && activeTab(state.value.tabs);
  if (view) void nextTick(() => focusFirstDayPane(view.active, "textarea"));
}
function firstDayAction(action: FirstDayAction) {
  dispatch({ type: "first-day", action });
  if (
    action.type === "start-suggestion" ||
    action.type === "show-suggestions"
  ) {
    const pane = action.pane;
    if (pane) void nextTick(() => focusFirstDayPane(pane, "textarea"));
  }
}
function focusFirstDayPane(id: string, selector: string) {
  sceneContent.value
    ?.querySelector<HTMLElement>(
      `[data-first-day-pane="${CSS.escape(id)}"] ${selector}`,
    )
    ?.focus();
}
const setupVisible = computed(() => {
  const s = state.value;
  return (
    !!s &&
    (finaleActive.value ||
      firstDayStep.value !== undefined ||
      ((s.creating || s.feature === "first-entry") &&
        s.firstEntry.step === "create") ||
      (s.feature === "onboarding" &&
        guided(s.onboarding) &&
        s.onboarding.presentation === "companion") ||
      (s.firstEntry.created &&
        (s.feature === "first-entry" ||
          s.feature === "ai" ||
          (s.feature === "onboarding" && guided(s.onboarding)))))
  );
});
const workspaceVisible = computed(() => {
  const s = state.value;
  return (
    !!s &&
    (finaleActive.value ||
      (!setupVisible.value &&
        !s.creating &&
        ![
          "first-entry",
          "ai",
          "components",
          "duo-trip",
          "setup-conversation",
          "auth-callback",
          "recovery",
        ].includes(s.feature) &&
        !(s.feature === "onboarding" && guided(s.onboarding))))
  );
});
let transport: Transport | undefined;
let timer: ReturnType<typeof setInterval> | undefined;
let alive = true;
let host = "";
let revision = -1;
let sequence = 0;
let optimistic: { sequence: number; command: Command }[] = [];
const requests = new Map<
  string,
  { resolve: (ok: boolean) => void; epoch: number; host: string }
>();
const pendingEntry = computed(() => {
  const s = state.value;
  return s?.pending &&
    ["selection", "creation", "first-entry", "removal"].includes(
      currentScreen(s),
    )
    ? s.pending
    : null;
});
const removing = computed(
  () =>
    state.value?.snapshot.known.find(
      (item) => item.id === state.value?.removingId,
    ) ?? null,
);
function dispatch(command: Command): void {
  if (!state.value || !transport) return;
  const current = state.value;
  if (command.type === "onboarding")
    command = { ...command, workspaceId: current.snapshot.current?.id ?? "" };
  if (command.type === "chat") command = { ...command, base: current.chat };
  if (command.type === "documents")
    command = { ...command, base: current.documents };
  if (command.type === "plugins")
    command = {
      ...command,
      base: current.plugins,
      workspaceId: current.snapshot.current?.id ?? "",
    };
  if (command.type === "navigation")
    command = { ...command, base: current.navigation };
  if (command.type === "editor") command = { ...command, base: current.editor };
  if (command.type === "ai") command = { ...command, base: current.ai };
  if (command.type === "settings")
    command = { ...command, base: current.settings };
  const next = ++sequence;
  optimistic.push({ sequence: next, command });
  state.value = reduceSimulation(current, command);
  if (
    !current.onboarding.confirmed &&
    state.value.onboarding.confirmed &&
    state.value.feature === "chat"
  )
    void nextTick(() => onboardingChat.value?.focusTitle());
  if (
    (current.creating || current.feature === "first-entry") &&
    state.value.feature === "workspace" &&
    !state.value.creating &&
    !state.value.firstEntry.created
  )
    void nextTick(() => {
      document
        .querySelector<HTMLButtonElement>(".workspace-entry .primary-choice")
        ?.focus();
    });
  void transport.send({
    type: "command",
    command,
    host,
    epoch: current.epoch,
    sequence: next,
  });
}
const settingsView = ref<InstanceType<typeof SettingsView>>();
function diagnosticsAction(action: DiagnosticsAction) {
  dispatch({ type: "diagnostics", action });
  if (action.type === "review")
    void nextTick(() => settingsView.value?.focusIncident());
}
function reviewNewIncident() {
  const kind = state.value?.diagnostics.pending;
  if (kind) diagnosticsAction({ type: "review", kind });
}
watch(
  () => {
    const current = state.value;
    if (!current) return "";
    return JSON.stringify([
      current.epoch,
      current.snapshot.open.flatMap(({ id }) => {
        const remote = linkedRemote(current.sync, id);
        return current.sync.statuses[id] === "sending" &&
          remote &&
          current.sync.accounts.includes(remote.account)
          ? [{ id, remoteId: remote.id, measured: !!remote.upload }]
          : [];
      }),
    ]);
  },
  (_key, _previous, onCleanup) => {
    if (!_key) return;
    const [, transfers] = JSON.parse(_key) as [
      number,
      { id: string; remoteId: string; measured: boolean }[],
    ];
    const stop = transfers.map(({ id, remoteId, measured }) => {
      const advance = () =>
        dispatch({
          type: "sync-transfer-step",
          id,
          remoteId,
          completedAt: Date.now(),
        });
      if (measured) {
        const timer = setInterval(advance, 400);
        return () => clearInterval(timer);
      }
      const timer = setTimeout(advance, 2000);
      return () => clearTimeout(timer);
    });
    onCleanup(() => stop.forEach((cancel) => cancel()));
  },
);
watch(
  () => {
    const current = state.value;
    const page = current?.synchronization;
    return page?.step === "restart-upload" &&
      current?.snapshot.open.some(({ id }) => id === page.workspaceId)
      ? `${current.epoch}:${page.restart?.key}`
      : null;
  },
  (upload, _, onCleanup) => {
    const key = state.value?.synchronization?.restart?.key;
    if (!upload || key === undefined) return;
    const timer = setInterval(() => {
      dispatch({
        type: "sync-action",
        action: { type: "restart-upload-step", key, now: Date.now() },
      });
    }, 400);
    onCleanup(() => clearInterval(timer));
  },
);
watch(
  () =>
    state.value?.synchronization?.step === "downloading"
      ? state.value.epoch
      : null,
  (epoch, _, onCleanup) => {
    if (epoch == null) return;
    const timer = setTimeout(
      () =>
        dispatch({
          type: "sync-action",
          action: { type: "finish-download", completedAt: Date.now() },
        }),
      1800,
    );
    onCleanup(() => clearTimeout(timer));
  },
);
watch(
  () =>
    state.value?.syncClose?.phase === "trying"
      ? state.value.syncClose.operation.request
      : null,
  (request, _, onCleanup) => {
    if (!request) return;
    const timer = setTimeout(
      () => dispatch({ type: "sync-close-choice", choice: "show" }),
      3000,
    );
    onCleanup(() => clearTimeout(timer));
  },
);
function openUpdateSettings(): void {
  dispatch({ type: "update-settings" });
  void nextTick(() =>
    document.querySelector<HTMLElement>(".settings-page-heading h2")?.focus(),
  );
}
function updateAction(action: UpdateAction): void {
  dispatch({ type: "updates", action });
}
function navigateShared(): void {
  if (!state.value) return;
  const current = state.value;
  const conversation =
    (current.scenario.startsWith("chat-") &&
      !current.scenario.startsWith("chat-queue-")) ||
    current.scenario.startsWith("ai-chat-") ||
    current.ai.screen === "chat" ||
    (onboardingSession.value && current.onboarding.confirmed);
  const tab = current.navigation.tabs.find(
    (tab) => tab.id === current.navigation.activeTab,
  );
  dispatch({
    type: "feature",
    feature: conversation && tab?.kind === "chat" ? "chat" : "navigation",
  });
}
function setGmailEnabled(enabled: boolean): void {
  const plugins = state.value?.plugins;
  if (!plugins?.gmailExperiment) return;
  dispatch({
    type: "plugins",
    state: {
      ...plugins,
      gmailExperiment: {
        ...plugins.gmailExperiment,
        enabled,
        selection: null,
        error: null,
      },
    },
  });
}
function openGmailSettings(): void {
  if (!state.value) return;
  dispatch({
    type: "settings",
    state: {
      ...state.value.settings,
      page: "experimental",
      detail: true,
      notice: "",
    },
  });
  dispatch({ type: "feature", feature: "settings" });
  void nextTick(() =>
    document.querySelector<HTMLElement>(".settings-page-heading h2")?.focus(),
  );
}
function openWorkspaceDocument(document: WorkspaceDocument) {
  if (!state.value?.settings.workspaceDocuments) return;
  dispatch({
    type: "settings",
    state: {
      ...state.value.settings,
      page: "workspace-context",
      detail: true,
      notice: "",
    },
  });
  dispatch({ type: "feature", feature: "settings" });
  void nextTick(() => settingsView.value?.focusWorkspaceDocument(document));
}
function openPlugins(): void {
  if (!state.value) return;
  dispatch({
    type: "plugins",
    state: {
      ...state.value.plugins,
      screen: "list",
      listSection: "tools",
      returnToDocuments: false,
    },
  });
  dispatch({ type: "feature", feature: "plugins" });
}
const appPlatform = computed(() => {
  const profile = state.value?.environment.profile;
  return !profile || profile === "duo" ? "ios" : profile;
});
// Browsers can ignore resizeTo. Bound the canvas to the requested size in a larger popup.
const browserSize = shallowRef<ViewSize>();
const previewBounds = computed(() => {
  const env = state.value?.environment;
  if (!env || env.profile !== "duo" || isTauri()) return;
  const { width, height } = browserSize.value ?? targetSize(env);
  return { maxWidth: width + "px", maxHeight: height + "px" };
});
let contentSize: ViewSize | undefined;
function onContentSize(size: ViewSize) {
  contentSize = size;
  void announce();
}
async function announce(): Promise<void> {
  const size = viewport();
  if (state.value?.environment.profile === "duo") size.content = contentSize;
  if (isTauri()) {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    const native = (await getCurrentWindow().innerSize()).toLogical(
      window.devicePixelRatio,
    );
    size.insetWidth = Math.max(0, native.width - window.innerWidth);
    size.insetHeight = Math.max(0, native.height - window.innerHeight);
  }
  if (alive) await transport?.send({ type: "hello", viewport: size });
}
const run: RunAction = (action, id, name) =>
  new Promise((resolve) => {
    if (!transport || !state.value || state.value.pending || requests.size) {
      resolve(false);
      return;
    }
    const request = crypto.randomUUID();
    requests.set(request, { resolve, epoch: state.value.epoch, host });
    void transport
      .send({
        type: "command",
        host,
        epoch: state.value.epoch,
        sequence: ++sequence,
        command: { type: "action", operation: { request, action, id, name } },
      })
      .catch(() => {
        requests.delete(request);
        resolve(false);
      });
  });
let parentFolder = "/Example/Workspaces";
provide(workspaceFormServices, {
  validationKey: () => state.value?.folderExists,
  async chooseParent(pick) {
    parentFolder = pick ? "/Example/Selected folder" : "/Example/Workspaces";
    return { id: "example-parent", name: "Workspaces", display: parentFolder };
  },
  async preflight(_parent, name) {
    if (state.value?.folderExists) throw "This folder already exists.";
    return `${parentFolder}/${name}`;
  },
});

onMounted(async () => {
  const connection = await connect("preview", (message) => {
    if (message.type === "resize") {
      browserSize.value = { width: message.width, height: message.height };
      window.resizeTo(
        message.width + window.outerWidth - window.innerWidth,
        message.height + window.outerHeight - window.innerHeight,
      );
      void announce();
      return;
    }
    if (
      message.type !== "state" ||
      (message.host === host && message.revision <= revision)
    )
      return;
    if (host !== message.host || state.value?.epoch !== message.state.epoch) {
      optimistic = [];
      initialMove.value = message.state.scenario === "tabs-move-pane";
    } else
      optimistic = optimistic.filter(
        (item) => item.sequence > message.acknowledged,
      );
    host = message.host;
    revision = message.revision;
    sequence = Math.max(sequence, message.acknowledged);
    state.value = optimistic.reduce(
      (current, item) => reduceSimulation(current, item.command),
      message.state,
    );
    for (const [request, pending] of requests) {
      if (message.state.completion?.request === request) {
        requests.delete(request);
        pending.resolve(message.state.completion.ok);
      } else if (
        pending.host !== host ||
        pending.epoch !== message.state.epoch
      ) {
        requests.delete(request);
        pending.resolve(false);
      }
    }
  });
  if (!alive) {
    connection.close();
    return;
  }
  transport = connection;
  void announce();
  timer = setInterval(onResize, 1000);
  window.addEventListener("resize", onResize);
  window.addEventListener("keydown", onDuoKey, true);
});
function onDuoKey(event: KeyboardEvent) {
  if (!state.value) return;
  const action = duoShortcut(event, state.value.environment);
  if (action) dispatch({ type: "duo", action });
}
const onResize = () => {
  void announce();
};
onBeforeUnmount(() => {
  alive = false;
  if (timer) clearInterval(timer);
  window.removeEventListener("resize", onResize);
  window.removeEventListener("keydown", onDuoKey, true);
  transport?.close();
  for (const pending of requests.values()) pending.resolve(false);
  requests.clear();
});
function openOnboardingDevelopment(id: string) {
  if (!state.value) return;
  dispatch({
    type: "plugins",
    state: { ...state.value.plugins, screen: "development", developmentId: id },
  });
  dispatch({ type: "feature", feature: "plugins" });
}
function openImportedFile(key: string) {
  if (!state.value) return;
  const editor = JSON.parse(JSON.stringify(state.value.editor));
  selectFile(editor, key);
  dispatch({ type: "editor", state: editor });
  dispatch({ type: "feature", feature: "editor" });
}
function openChatFile(path: string) {
  const file = state.value?.editor.files.find(
    (file) =>
      !file.deleted &&
      (file.folder ? `${file.folder}/${file.name}` : file.name) === path,
  );
  if (file) openImportedFile(file.key);
}
function openImport() {
  dispatch({
    type: "onboarding",
    action: state.value?.onboarding.sourceConversation.messages.length
      ? { type: "open-source-chat" }
      : { type: "patch", patch: { step: "import-chat" } },
  });
  dispatch({ type: "feature", feature: "onboarding" });
}
</script>

<template>
  <PreviewEnvironment
    v-if="state"
    v-slot="{ envelope, fold }"
    :state="state.environment"
    @content-size="onContentSize"
    :data-workspace-accent="
      usesWorkspaceAccent ? state.settings.accent : undefined
    "
    :style="[
      previewBounds,
      usesWorkspaceAccent
        ? accentStyle(state.settings.accent)
        : contentAccentStyle('violet'),
    ]"
  >
    <div class="scene-stack">
      <div
        ref="sceneContent"
        class="scene-content"
        :class="{ 'with-handoff': firstDayHandoff }"
        :inert="
          !!guide || !!pendingEntry || state.syncClose?.phase === 'trying'
        "
        :aria-hidden="guide ? true : undefined"
      >
        <ConversationSetup
          v-if="state.feature === 'setup-conversation' || setupVisible"
          :key="`conversation-setup-${host}-${state.epoch}`"
          :state="state.setupConversation"
          :workspace-name="state.snapshot.current?.name ?? 'Field notes'"
          :mobile="state.snapshot.mobile"
          :entry="
            state.firstEntry.created ||
            state.creating ||
            state.feature === 'first-entry'
              ? state.firstEntry
              : undefined
          "
          :steps="state.firstDay ? firstDayCopy.steps : undefined"
          :handoff="firstDayHandoff"
          :class="{ 'workspace-handoff': firstDayHandoff }"
          :preparation-step="
            setupVisible
              ? (firstDayStep ?? (state.firstEntry.step === 'create' ? 0 : 1))
              : undefined
          "
          @action="dispatch({ type: 'setup-conversation', action: $event })"
          @handoff-action="firstDayAction"
          @handoff-time="finaleTime = $event"
          @navigate="dispatch({ type: 'feature', feature: $event })"
        >
          <template #preparation="{ step }">
            <FirstEntry
              v-if="step === 0"
              embedded
              :state="{ ...state.firstEntry, step: 'create', created: false }"
              :run="run"
              :busy="!!state.pending"
              :error="state.error"
              :name="state.draftName"
              @update:name="dispatch({ type: 'draft', name: $event })"
              @action="dispatch({ type: 'first-entry', action: $event })"
              @cancel="dispatch({ type: 'creating', value: false })"
            />
            <FirstSetup
              v-else-if="step === 1 || state.firstEntry.step === 'paused'"
              embedded
              :first-day="!!state.firstDay"
              :state="{
                ...state.firstEntry,
                step: state.firstEntry.step === 'paused' ? 'paused' : 'ai',
              }"
              :ai="state.ai"
              :onboarding="state.onboarding"
              :workspace="state.snapshot.current?.name ?? state.draftName"
              @action="dispatch({ type: 'first-entry', action: $event })"
              @ai="dispatch({ type: 'ai', state: $event })"
            />
            <FirstDaySetup
              v-else-if="state.firstDay"
              :step="step === 2 ? 'explanation' : 'context'"
              :state="state.firstDay"
              @action="firstDayAction"
            />
          </template>
        </ConversationSetup>
        <RecoveryView
          v-else-if="state.feature === 'recovery'"
          :key="`recovery-${host}-${state.epoch}`"
          :state="state.recovery"
          :mobile="state.snapshot.mobile"
          @action="dispatch({ type: 'recovery', action: $event })"
        />
        <AuthCallbackView
          v-else-if="state.feature === 'auth-callback'"
          :key="`callback-${host}-${state.epoch}`"
          :state="state.callback"
          @action="dispatch({ type: 'auth-callback', action: $event })"
        />
        <TripView
          v-else-if="state.trip"
          :key="`trip-${host}-${state.epoch}`"
          :trip="state.trip"
          :environment="state.environment"
          @action="dispatch({ type: 'trip', action: $event })"
        />
        <ComponentLibraryView
          v-else-if="state.feature === 'components'"
          :key="`${host}-${state.epoch}`"
          :state="state.components"
          :platform="appPlatform"
          @patch="dispatch({ type: 'components', patch: $event })"
        />
        <FirstEntry
          v-else-if="state.feature === 'first-entry' || state.creating"
          :key="`${host}-${state.epoch}`"
          :state="state.firstEntry"
          :run="run"
          :busy="!!state.pending"
          :error="state.error"
          :name="state.draftName"
          @update:name="dispatch({ type: 'draft', name: $event })"
          @action="dispatch({ type: 'first-entry', action: $event })"
          @cancel="dispatch({ type: 'creating', value: false })"
        />
        <OnboardingView
          v-else-if="state.feature === 'onboarding' && guided(state.onboarding)"
          :key="`${host}-${state.epoch}`"
          :state="state.onboarding"
          :developments="state.plugins.developments"
          @action="dispatch({ type: 'onboarding', action: $event })"
          @development="openOnboardingDevelopment"
          @file="openImportedFile"
        />
        <AiView
          v-else-if="state.feature === 'ai'"
          :key="`${host}-${state.epoch}`"
          :state="state.ai"
          @update:state="dispatch({ type: 'ai', state: $event })"
        />
        <SyncApprovalDevice
          v-if="state.synchronization?.pairing"
          v-show="approvalDeviceVisible"
          :key="state.synchronization.pairing.id"
          :request="state.synchronization.pairing"
          :mobile="state.snapshot.mobile"
          :visible="approvalDeviceVisible"
          @decision="
            (type, requestId) =>
              dispatch({ type: 'sync-action', action: { type, requestId } })
          "
        />
        <div
          v-if="workspaceVisible && !approvalDeviceVisible"
          ref="workspaceDestination"
          class="workspace-destination"
          :class="{ 'show-synchronization': standaloneSynchronization }"
          :style="
            finaleActive
              ? {
                  transform: `scale(${finale.workspaceScale})`,
                  transformOrigin: '50% 50%',
                }
              : undefined
          "
          :inert="finaleActive ? true : undefined"
          :aria-hidden="finaleActive ? true : undefined"
        >
          <main
            v-if="standaloneSynchronization && state.synchronization"
            class="settings-view standalone-synchronization"
            aria-labelledby="standalone-sync-title"
          >
            <div class="settings-content-inner">
              <header class="settings-page-heading">
                <SituateIconButton
                  icon="back"
                  :label="
                    managementDetail
                      ? synchronizationCopy.backToSynchronization
                      : state.synchronization.mode === 'account' &&
                          state.synchronization.step !== 'account-settings'
                        ? synchronizationCopy.backToAccount
                        : requesterWorkspaceStep
                          ? 'Back'
                          : 'Back to workspaces'
                  "
                  @click="closeSynchronization"
                />
                <h2
                  id="standalone-sync-title"
                  ref="synchronizationTitle"
                  tabindex="-1"
                >
                  {{
                    managedWorkspace?.name ??
                    (state.synchronization.mode === "bring"
                      ? "Bring a workspace from sync"
                      : state.synchronization.mode === "account"
                        ? synchronizationCopy.accountTitle
                        : "Synchronization")
                  }}
                </h2>
              </header>
              <SynchronizationView
                :page="state.synchronization"
                :known="state.snapshot.known"
                :store="state.sync"
                @action="dispatch({ type: 'sync-action', action: $event })"
              />
            </div>
          </main>
          <AppSurface
            :key="`${host}-${state.epoch}`"
            :state="state.snapshot"
            :run="run"
            :busy="!!state.pending"
            :collapsible="state.feature !== 'workspace'"
            :collapsed="state.sidebarCollapsed"
            @update:collapsed="dispatch({ type: 'sidebar', collapsed: $event })"
            :error="state.error"
            :entry-visible="state.entryVisible"
            retry-available
            settings-available
            :synchronization-available="synchronizationAvailable"
            :sync-status="workspaceSyncStatus"
            @synchronization="openSynchronization"
            @sync-settings="reviewWorkspaceSync"
            plugins-available
            @plugins="openPlugins"
            :settings-active="
              paneSettingsActive ||
              state.feature === 'settings' ||
              (state.feature === 'plugins' &&
                state.plugins.screen !== 'development')
            "
            @settings="openWorkspaceSettings"
            :creating="state.creating"
            :removing="removing"
            :draft-name="state.draftName"
            @update:creating="dispatch({ type: 'creating', value: $event })"
            @update:removing="
              dispatch({ type: 'removing', id: $event?.id ?? null })
            "
            @update:draft-name="dispatch({ type: 'draft', name: $event })"
            @back="dispatch({ type: 'entry', visible: false })"
            @opened="dispatch({ type: 'entry', visible: false })"
            @workspaces="dispatch({ type: 'entry', visible: true })"
            @retry="run('reload')"
          >
            <template v-if="isDiagnosticsScenario(state.scenario)" #footer>
              <IncidentIndicator
                :active="!!state.diagnostics.pending"
                @review="reviewNewIncident"
              />
            </template>
            <template
              v-if="state.feature !== 'workspace'"
              #default="navigation"
            >
              <TabsView
                v-if="state.feature === 'tabs'"
                ref="topicsView"
                :show-navigation="navigation.showNavigation"
                :key="state.snapshot.current?.id"
                :state="state.tabs"
                :space="
                  state.environment.profile === 'duo'
                    ? { ...envelope, fold }
                    : undefined
                "
                :initial-move="initialMove"
                :conversation-tab-titles="
                  !!modeConversation || !!firstDayWorkspace
                "
                @initial-move-opened="initialMove = false"
                :mobile="state.snapshot.mobile"
                :workspace-name="state.snapshot.current?.name ?? 'Field notes'"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                @action="dispatch({ type: 'tabs', action: $event })"
                @open-navigation="navigation.openNavigation"
              >
                <template #pane="{ pane, active }">
                  <ScheduledActivity
                    v-if="
                      currentView(pane) === 'activity' &&
                      pane.availability === 'ready'
                    "
                    :key="state.epoch"
                    :schedules="state.plugins.schedules"
                    :plugins="state.plugins.plugins"
                    :start-run="startScheduleRun"
                    @change="changeSchedule"
                  />
                  <template
                    v-else-if="
                      modeConversation &&
                      conversationId(pane) === modeConversation.id &&
                      pane.availability === 'ready'
                    "
                  >
                    <SituateErrorScreen
                      v-if="state.plugins.generalError"
                      :message="pluginCopy.generalError"
                    />
                    <PluginDevelopment
                      v-else
                      :key="modeConversation.id"
                      embedded
                      :title="
                        state.tabs.conversations[modeConversation.id]?.title
                      "
                      :state="{
                        ...state.plugins,
                        developmentId: modeConversation.id,
                      }"
                      :navigation-open="navigation.navigationOpen"
                      @update:state="
                        dispatch({ type: 'plugins', state: $event })
                      "
                      @access="openPluginAccess"
                    >
                      <template
                        v-if="chatMode?.placement === 'composer'"
                        #composer-options
                      >
                        <ChatModeAction
                          placement="composer"
                          :mode="chatMode.active"
                          :working="modeWorking"
                          @change="toggleChatMode"
                        />
                      </template>
                    </PluginDevelopment>
                  </template>
                  <ConversationBody
                    v-else-if="
                      (firstDayWorkspace ||
                        state.settings.workspaceDocuments) &&
                      pane.availability === 'ready' &&
                      state.tabs.conversations[conversationId(pane)]
                    "
                    :key="conversationId(pane)"
                    :data-first-day-pane="
                      firstDayWorkspace ? pane.id : undefined
                    "
                    :active="active"
                    :focus-on-mount="!!state.settings.workspaceDocuments"
                    @open-workspace-document="openWorkspaceDocument"
                    :conversation="
                      state.tabs.conversations[conversationId(pane)]!
                    "
                    @action="dispatch({ type: 'tabs', action: $event })"
                  >
                    <template
                      v-if="showFirstSteps(conversationId(pane))"
                      #greeting
                    >
                      <FirstSteps
                        :suggestions="firstSteps"
                        :teach-method="showTeachMethod"
                        :mobile="state.snapshot.mobile"
                        @teach="firstDayAction({ type: 'teach-method' })"
                        @start="
                          firstDayAction({
                            type: 'start-suggestion',
                            suggestion: $event,
                            pane: pane.id,
                          })
                        "
                        @hide="
                          firstDayAction({
                            type: 'show-suggestions',
                            visible: false,
                            pane: pane.id,
                          })
                        "
                      />
                    </template>
                  </ConversationBody>
                  <PaneBody
                    v-else
                    :pane="pane"
                    :active="active"
                    :state="state.tabs"
                    :settings-available="synchronizationAvailable"
                    @action="dispatch({ type: 'tabs', action: $event })"
                  />
                </template>
                <template #pane-actions="{ pane }">
                  <template
                    v-if="
                      chatMode?.placement === 'pane' &&
                      conversationId(pane) === modeConversation?.id &&
                      pane.availability === 'ready' &&
                      !state.plugins.generalError
                    "
                  >
                    <div role="separator" />
                    <ChatModeAction
                      placement="pane"
                      :mode="chatMode.active"
                      :working="modeWorking"
                      @change="toggleChatMode"
                    />
                  </template>
                </template>
                <template
                  v-if="synchronizationAvailable"
                  #settings="{ pane, active }"
                >
                  <WorkspaceSettingsPane
                    :state="state"
                    :pane="pane"
                    :active="active"
                    @command="dispatch"
                    @plugins="openPlugins"
                    @gmail-toggle="setGmailEnabled"
                    @open-guide="openGuide"
                  />
                </template>
              </TabsView>
              <OnboardingView
                v-else-if="state.feature === 'onboarding' && !finaleActive"
                :show-navigation="navigation.showNavigation"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                @open-navigation="navigation.openNavigation"
                :state="state.onboarding"
                :developments="state.plugins.developments"
                @action="dispatch({ type: 'onboarding', action: $event })"
                @development="openOnboardingDevelopment"
                @file="openImportedFile"
              />
              <PluginView
                v-else-if="state.feature === 'plugins'"
                :state="state.plugins"
                :documents="state.documents"
                @abort="
                  dispatch({
                    type: 'plugin-action',
                    action: 'abort',
                    id: $event,
                    workspaceId: state.snapshot.current?.id ?? '',
                  })
                "
                :mobile="state.snapshot.mobile"
                :workspace-name="state.snapshot.current?.name ?? 'Field notes'"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                :show-navigation="navigation.showNavigation"
                @update:state="dispatch({ type: 'plugins', state: $event })"
                @open-navigation="navigation.openNavigation"
                @settings="openWorkspaceSettings"
                @gmail-settings="openGmailSettings"
                @update:documents="
                  dispatch({
                    type: 'documents',
                    state: $event,
                    workspaceId: state.snapshot.current?.id ?? '',
                  })
                "
                @documents="dispatch({ type: 'feature', feature: 'documents' })"
              />
              <DictationView
                v-else-if="state.feature === 'dictation'"
                :state="state.dictation"
                :covered="!!state.dictationNavigation"
                :workspace="state.snapshot.current!.id"
                :mobile="state.snapshot.mobile"
                :show-navigation="navigation.showNavigation"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                @open-navigation="navigation.openNavigation"
                @action="dispatch({ type: 'dictation', action: $event })"
                @settings="dispatch({ type: 'dictation-settings' })"
              />
              <SettingsView
                v-else-if="state.feature === 'settings'"
                ref="settingsView"
                :state="state.settings"
                :diagnostics="state.diagnostics"
                @diagnostics-action="diagnosticsAction"
                :dictation="state.dictation"
                :updates="state.updates"
                @update-action="updateAction"
                @dictation-action="
                  dispatch({ type: 'dictation', action: $event })
                "
                :mobile="state.snapshot.mobile"
                :workspace-name="state.snapshot.current?.name ?? 'Field notes'"
                :platform="appPlatform"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                :show-navigation="navigation.showNavigation"
                @update:state="dispatch({ type: 'settings', state: $event })"
                :gmail-enabled="state.plugins.gmailExperiment?.enabled"
                :show-first-steps="
                  firstDayWorkspace
                    ? !firstDayWorkspace.hideFirstSteps
                    : undefined
                "
                @gmail-toggle="setGmailEnabled"
                @workspace-context-chat="
                  dispatch({ type: 'workspace-context-chat', document: $event })
                "
                @first-steps-change="
                  firstDayAction({ type: 'show-suggestions', visible: $event })
                "
                @plugins="openPlugins"
                @open-guide="openGuide"
                @open-navigation="navigation.openNavigation"
              />
              <DocumentsView
                v-else-if="state.feature === 'documents'"
                :key="state.snapshot.current?.id"
                :state="state.documents"
                :mobile="state.snapshot.mobile"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                :show-navigation="navigation.showNavigation"
                @update:state="
                  dispatch({
                    type: 'documents',
                    state: $event,
                    workspaceId: state.snapshot.current?.id ?? '',
                  })
                "
                @open-navigation="navigation.openNavigation"
                @sources="
                  (action, id) =>
                    dispatch({
                      type: 'document-sources',
                      action,
                      id,
                      workspaceId: state?.snapshot.current?.id ?? '',
                    })
                "
              />
              <FileEditorView
                v-else-if="state.feature === 'editor'"
                :state="state.editor"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                :show-navigation="navigation.showNavigation"
                :guided-file="
                  methodStep === 'find' ? methodPlaceholder : undefined
                "
                @update:state="dispatch({ type: 'editor', state: $event })"
                @open-navigation="navigation.openNavigation"
              />
              <QueueView
                v-else-if="state.feature === 'chat-queue'"
                :state="state.chatQueue"
                :show-navigation="navigation.showNavigation"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                @action="dispatch({ type: 'chat-queue', action: $event })"
                @open-navigation="navigation.openNavigation"
              />
              <ChatView
                v-else-if="state.feature === 'chat' || finaleActive"
                ref="onboardingChat"
                mode-session="workspace-chat"
                :state="state.chat"
                :show-navigation="navigation.showNavigation"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                @update:state="dispatch({ type: 'chat', state: $event })"
                @answer="dispatch({ type: 'chat-answer', response: $event })"
                @file="openChatFile"
                @open-navigation="navigation.openNavigation"
              />
              <NavigationView
                v-else
                :state="state.navigation"
                :navigation-id="navigation.navigationId"
                :navigation-open="navigation.navigationOpen"
                :show-navigation="navigation.showNavigation"
                @update:state="dispatch({ type: 'navigation', state: $event })"
                @open-navigation="navigation.openNavigation"
              >
                <template #chat-options="{ conversationId }"
                  ><ChatModelPicker
                    :conversation-id="conversationId"
                    :state="state.settings"
                    @update:state="
                      dispatch({ type: 'settings', state: $event })
                    "
                /></template>
              </NavigationView>
            </template>
            <template
              v-if="state.feature !== 'workspace'"
              #sidebar-content="sidebar"
            >
              <SituateButton
                variant="plain"
                v-if="tabScenario && state.feature !== 'tabs'"
                type="button"
                class="feature-link"
                @click="
                  dispatch({ type: 'feature', feature: 'tabs' });
                  sidebar.closeNavigation();
                "
              >
                <SituateIcon :name="firstDayWorkspace ? 'chat' : 'split'" />{{
                  firstDayWorkspace ? methodCopy.backToChat : tabCopy.backToTabs
                }}
              </SituateButton>
              <SituateButton
                variant="plain"
                v-if="!tabScenario || firstDayWorkspace"
                type="button"
                class="feature-link"
                data-guide-anchor="files"
                :aria-current="state.feature === 'editor' ? 'page' : undefined"
                @click="openFiles(sidebar.closeNavigation)"
              >
                <SituateIcon name="folder" />Files
              </SituateButton>
              <SituateButton
                variant="plain"
                v-if="!tabScenario"
                type="button"
                class="feature-link"
                :aria-current="
                  state.feature === 'documents' ? 'page' : undefined
                "
                @click="
                  openWorkspaceView('documents');
                  sidebar.closeNavigation();
                "
              >
                <SituateIcon name="notes" />{{ documentContent.title }}
              </SituateButton>
              <template v-if="state.scenario.startsWith('dictation-')">
                <SituateButton
                  v-for="chat in ['a', 'b'] as const"
                  :key="chat"
                  variant="plain"
                  class="feature-link"
                  :aria-current="
                    state.feature === 'dictation' &&
                    state.dictation.selected[state.snapshot.current!.id] ===
                      chat
                      ? 'page'
                      : undefined
                  "
                  @click="
                    ($event.currentTarget as HTMLElement).focus();
                    dispatch({
                      type: 'dictation',
                      action: {
                        type: 'select',
                        workspace: state.snapshot.current!.id,
                        chat,
                      },
                    });
                    sidebar.closeNavigation();
                  "
                >
                  <SituateIcon name="chat" />{{
                    chat === "a"
                      ? dictationCopy(state.dictation.language).chatA
                      : dictationCopy(state.dictation.language).chatB
                  }}
                </SituateButton>
              </template>
              <NavigationSidebar
                v-else
                :state="state.navigation"
                :topics="topicsNavigation ? state.tabs : undefined"
                :unlisted-conversation-id="unlistedConversationId"
                :hide-unused-conversations="!!firstDayWorkspace"
                @topic-action="dispatch({ type: 'tabs', action: $event })"
                :hidden-views="tabScenario ? [] : ['documents']"
                @update:state="dispatch({ type: 'navigation', state: $event })"
                @navigate="
                  topicsNavigation ? navigateTopics() : navigateShared();
                  sidebar.closeNavigation();
                "
              >
                <template
                  v-if="chatMode?.placement === 'conversation'"
                  #conversation-actions="{ id, close }"
                >
                  <ChatModeAction
                    v-if="id === modeConversation?.id"
                    placement="conversation"
                    :mode="chatMode.active"
                    :working="modeWorking"
                    @change="
                      toggleChatMode();
                      close();
                    "
                  />
                </template>
                <template #conversation-items>
                  <SituateButton
                    v-if="
                      state.setupConversation.entered ||
                      state.scenario.startsWith('setup-conversation-')
                    "
                    variant="plain"
                    class="feature-link"
                    @click="
                      dispatch({
                        type: 'feature',
                        feature: 'setup-conversation',
                      });
                      sidebar.closeNavigation();
                    "
                    >{{ setupConversationCopy.title }}</SituateButton
                  >
                  <SituateButton
                    variant="plain"
                    v-if="
                      onboardingSession &&
                      (hasImport(state.onboarding) ||
                        state.onboarding.sourceConversation.messages.length)
                    "
                    class="feature-link"
                    @click="
                      openImport();
                      sidebar.closeNavigation();
                    "
                  >
                    {{ onboardingFlow.importTitle }}
                  </SituateButton>

                  <PluginSidebar
                    v-if="!modeConversation"
                    :state="state.plugins"
                    :active="state.feature === 'plugins'"
                    @update:state="dispatch({ type: 'plugins', state: $event })"
                    @navigate="
                      dispatch({ type: 'feature', feature: 'plugins' });
                      sidebar.closeNavigation();
                    "
                  />
                </template>
              </NavigationSidebar>
            </template>
          </AppSurface>
        </div>
      </div>
      <WorkspaceActionStatus
        v-if="pendingEntry"
        :key="`${host}-${state.epoch}-${pendingEntry.request}`"
        :action="pendingEntry.action"
      />
      <DictationDialog
        v-if="state.dictationNavigation"
        :state="state.dictation"
        :file-blocked="
          state.dictationNavigation.type === 'action' &&
          state.editor.files.some((file) => file.saveError)
        "
        :agent-working="
          state.dictationNavigation.type === 'action' &&
          Object.values(state.dictation.drafts).some((draft) => draft.working)
        "
        @review-file="
          dispatch({ type: 'dictation-confirm', discard: false });
          dispatch({ type: 'feature', feature: 'editor' });
        "
        @decide="dispatch({ type: 'dictation-confirm', discard: $event })"
      />
      <UpdateNotice
        v-if="
          state.updates.enabled && state.snapshot.current && !state.entryVisible
        "
        :state="state.updates"
        :above-composer="
          ['chat', 'chat-queue', 'dictation', 'tabs'].includes(state.feature)
        "
        @open="openUpdateSettings"
      />
      <UpdateDialogs :state="state.updates" @action="updateAction" />
      <SyncLifecycleDialogs
        v-if="synchronizationAvailable"
        :closing="state.syncClose?.phase"
        :workspace="state.snapshot.current?.name"
        :status="state.sync.statuses[state.syncClose?.operation.id ?? '']"
        :storage-limit="state.syncLimit"
        @choose="chooseSyncClose"
        @dismiss-limit="dispatch({ type: 'sync-dismiss-limit' })"
      />
      <ImportStatus
        v-if="
          onboardingSession &&
          hasImport(state.onboarding) &&
          state.onboarding.importState !== 'ready' &&
          !(
            state.feature === 'onboarding' &&
            (['source-chat', 'samples'].includes(state.onboarding.step) ||
              (state.onboarding.step === 'import-chat' &&
                state.onboarding.sourceConversation.messages.length))
          )
        "
        :inert="finaleActive ? true : undefined"
        :aria-hidden="finaleActive ? true : undefined"
        :state="state.onboarding"
        @open="openImport"
      />
      <GuideOverlay
        v-if="methodGuide && sceneContent && !guide"
        :scope="sceneContent"
        :step="methodGuide"
        :close-label="methodCopy.close"
        @close="closeWorkingMethod"
        @advance="advanceWorkingMethod"
      />
      <GuideView
        v-if="guide"
        :key="state.epoch"
        :entry="guide"
        @close="closeGuide"
      />
    </div>
  </PreviewEnvironment>
</template>

<style scoped>
.scene-stack {
  position: relative;
  background: var(--situate-paper);
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}
.workspace-destination {
  height: 100%;
  min-height: 0;
}
.show-synchronization > :not(.standalone-synchronization) {
  display: none;
}
.standalone-synchronization {
  height: 100%;
  overflow: auto;
  overscroll-behavior: contain;
}
.standalone-synchronization > .settings-content-inner {
  width: 100%;
  box-sizing: border-box;
}
.scene-content {
  flex: 1;
  min-height: 0;
  overflow: hidden;
}
.with-handoff {
  position: relative;
}
.scene-content > .workspace-handoff {
  position: absolute;
  inset: 0;
  z-index: 2;
  background: transparent;
}
.feature-link {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  min-height: 44px;
  padding: 12px;
  border: 0;
  border-radius: var(--situate-radius-control);
  background: transparent;
  color: var(--situate-ink);
  text-align: left;
  font-size: var(--situate-text-small);
}
.feature-link[aria-current="page"] {
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
</style>
