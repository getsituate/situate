<script setup lang="ts">
import {
  SituateButton,
  SituateDialog,
  SituateScrollbars,
  selectEnvironment,
  SituateLoading,
} from "@situate/ui";
import { t, localizeError } from "@situate/localization";
import {
  computed,
  defineAsyncComponent,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  shallowRef,
  provide,
  useTemplateRef,
  watch,
} from "vue";
import { invoke, isTauri } from "@tauri-apps/api/core";
import ErrorDialog from "./errors/ErrorDialog.vue";
import RecoveryRoot from "./errors/RecoveryRoot.vue";
import { trackDailyActivity } from "./analytics/runtime";
import AnalyticsSettings from "./analytics/AnalyticsSettings.vue";
import { captureIncident, retainIncidentScopes } from "./errors/runtime";
import { installRecoveryLifecycle, recoveryPreparing } from "./errors/native";
import {
  retainedWorkspaces,
  releaseWorkspace,
  workspaceSession,
} from "./files/sessions";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { listenInWindow } from "./window-events";
import { listenForSounds } from "./sounds/runtime";
import {
  workspaceSyncSetup,
  type TransferEvent,
} from "./synchronization/setup";
import { useSyncClose } from "./synchronization/useSyncClose";
import {
  exchangeChanged,
  workspaceExchange,
  type ExchangeReply,
} from "./synchronization/exchange-status";
import SyncCloseDialog from "./synchronization/SyncCloseDialog.vue";
import { onBackButtonPress } from "@tauri-apps/api/app";
const DictationConfirmation = defineAsyncComponent(
  () => import("./dictation/DictationConfirmation.vue"),
);
import {
  confirmation,
  dictation,
  confirmDiscardDictation,
  initializeDictation,
  stopDictationListeners,
} from "./dictation/runtime";
const AppShell = defineAsyncComponent(
  () => import("./components/AppShell.vue"),
);
const flushLayouts = async (scope?: string) =>
  (await import("./layout/session")).flushLayouts(scope);
let layoutRuntime: typeof import("./layout/runtime") | undefined;
import { recoveryMode, resumePlugins } from "./recovery";
const WorkspaceCloseDialog = defineAsyncComponent(
  () => import("./components/WorkspaceCloseDialog.vue"),
);
const WorkspaceEntry = defineAsyncComponent(
  () => import("./workspaces/WorkspaceEntry.vue"),
);
import FileLifecycle from "./files/FileLifecycle.vue";
import { LifecycleCoordinator } from "./lifecycle";
import {
  answerQuitProbe,
  automaticReady,
  observeReturnActivity,
  initializeUpdates,
  stopUpdatesListeners,
  updates,
} from "./updates/runtime";
import UpdateNotice from "./updates/UpdateNotice.vue";
const UpdateSettings = defineAsyncComponent(
  () => import("./updates/UpdateSettings.vue"),
);
import {
  diagnosticsFor,
  retainDiagnostics,
  stopDiagnostics,
} from "./diagnostics";
import {
  closeChats,
  refreshWorkspaceChats,
  workspaceChatActivity,
  saveChatDrafts,
  workspaceConversations,
} from "./ai/chat";
import { useVisualViewport } from "./use-visual-viewport";
import { useLocalization } from "./settings/useLocalization";
import { useAppearance } from "./settings/useAppearance";
import {
  action,
  snapshot,
  displayWorkspaceName,
  isIosProviderWorkspace,
  supportsWorkspaceSync,
  type Action,
  type RunAction,
  type Snapshot,
  type Workspace,
} from "./workspaces/api";

const AiSetup = defineAsyncComponent(() => import("./ai/AiSetup.vue"));
const loadOnboardingHost = () => import("./onboarding/OnboardingHost.vue");
const OnboardingHost = defineAsyncComponent(loadOnboardingHost);
const SetupFinale = defineAsyncComponent(
  () => import("./onboarding/SetupFinale.vue"),
);
import { mobileOnboarding } from "./onboarding/platform";
import { creationTransition } from "./onboarding/creation-transition";
import { useSetupTransition } from "./onboarding/use-setup-transition";
import { panelExit, panelHandoff } from "./onboarding/setup-transition";
const error = ref<unknown>("");
const creationPending = ref(false);
const creationRoot = ref<HTMLElement>();
const creationClock = useSetupTransition(
  creationRoot,
  () => !!error.value,
  () => null,
);
provide(creationTransition, {
  frame: computed(() =>
    creationClock.active.value ? creationClock.frame.value : undefined,
  ),
  restoreFocus: ref(false),
  leave: leaveCreation,
  finish: creationClock.finish,
});
async function leaveCreation() {
  const { finished } = creationClock.start(0, 1, "step", [
    panelExit,
    panelHandoff,
  ]);
  let stop: (() => void) | undefined;
  try {
    await Promise.race([
      finished,
      new Promise<void>((resolve) => {
        stop = watch(
          () => creationClock.frame.value.phase,
          (phase) => {
            if (phase !== "leaving") resolve();
          },
          { immediate: true },
        );
      }),
    ]);
  } finally {
    stop?.();
  }
}
const creationAccent = ref<import("./settings/accents").Accent>();
let onboardingState: typeof import("./onboarding/session") | undefined;
let firstDayState: typeof import("./onboarding/first-day") | undefined;
import type { OnboardingRecord } from "./onboarding/types";
const setupProgress =
  shallowRef<
    ReturnType<typeof import("./onboarding/session").onboardingSession>
  >();
const setupRecord = computed(() => setupProgress.value?.state.record);
useVisualViewport();
const state = ref<Snapshot | null>(null);
watch(
  () => state.value?.error,
  (failure) => {
    if (failure)
      captureIncident(
        state.value?.current ? "workspace" : "startup",
        failure,
        state.value?.current?.id,
      );
  },
);
const mobile = computed(() => !!state.value?.mobile);
provide(selectEnvironment, { mobile });
provide(mobileOnboarding, mobile);
const workspaceAction = ref<Action>();
const busy = computed(() => !!workspaceAction.value);
const closingLogin = ref(false);
const nativeCloseRequests = ref(0);
const closingWorkspace = computed(
  () =>
    workspaceAction.value === "close" ||
    closingLogin.value ||
    (!!state.value?.current && nativeCloseRequests.value > 0),
);
const resumingPlugins = ref(false);
const recoveryError = ref<unknown>();
async function resumeAllPlugins() {
  const scope = state.value?.current?.id;
  if (!scope || resumingPlugins.value) return;
  resumingPlugins.value = true;
  recoveryError.value = undefined;
  try {
    await resumePlugins(scope);
  } catch (error) {
    recoveryError.value = error;
  } finally {
    resumingPlugins.value = false;
  }
}
let pendingAction: Promise<void> | undefined;
const entryVisible = ref(false);
const replacementCreation = ref(false);
const entryAnalyticsOpen = ref(false);
const workspaceScope = computed(() =>
  entryVisible.value ? null : (state.value?.current?.id ?? null),
);
trackDailyActivity(() => workspaceScope.value);
const {
  snapshot: appearanceSnapshot,
  accent,
  theme,
  loading: appearanceLoading,
  saving: appearanceSaving,
  error: appearanceError,
  reload: reloadAppearance,
  update: updateAccent,
  flush: flushAppearance,
} = useAppearance(workspaceScope, creationAccent);
const {
  snapshot: localeSnapshot,
  loading: localeLoading,
  saving: localeSaving,
  error: localeError,
  reload: reloadLocale,
  update: updateLocale,
} = useLocalization(workspaceScope);
const appShell = useTemplateRef<InstanceType<typeof AppShell>>("appShell");
const settingsScope = ref("");
const globalUpdatesOpen = ref(false);
async function showUpdates(): Promise<void> {
  if (!dictation.owner && (await appShell.value?.showUpdates())) return;
  globalUpdatesOpen.value = true;
}
const closeDialogControl =
  useTemplateRef<InstanceType<typeof WorkspaceCloseDialog>>(
    "closeDialogControl",
  );
const closeDialog = computed(() => closeDialogControl.value?.element);
const closeDialogNeeded = ref(false);
const closeDialogReady = new Promise<HTMLDialogElement>((resolve) => {
  watch(
    closeDialog,
    (element) => {
      if (element) resolve(element);
    },
    { once: true },
  );
});
const closingModel = ref(false);
const stoppingClose = ref(false);
let closeScope: string | undefined;
async function showCloseDialog(
  scope = state.value?.current?.id,
  processes = false,
): Promise<void> {
  if (!scope || closeScope) return;
  closeScope = scope;
  closeDialogNeeded.value = true;
  closingModel.value =
    !processes && workspaceChatActivity(scope).selectingModel;
  const dialog = await closeDialogReady;
  if (alive && closeScope === scope) dialog.showModal();
}
const setup = useTemplateRef<InstanceType<typeof AiSetup>>("setup");
const onboarding =
  useTemplateRef<InstanceType<typeof OnboardingHost>>("onboarding");
const developmentHandoffFailed = ref(false);
const celebration = ref<{
  scope: string;
  record?: OnboardingRecord;
  generation: number;
  ready: boolean;
  finished: boolean;
  reveal: boolean;
  scale: number;
}>();
let handoffGeneration = 0;
let celebrationFocus: { scope: string; firstSteps: boolean } | undefined;
watch(
  [appShell, celebration],
  ([shell, pending]) => {
    if (shell && pending?.ready && pending.finished) void finishCelebration();
    if (
      !pending &&
      shell &&
      celebrationFocus &&
      celebrationFocus.scope === workspaceScope.value
    ) {
      const { scope, firstSteps } = celebrationFocus;
      const generation = handoffGeneration;
      const previousFocus = document.activeElement;
      celebrationFocus = undefined;
      // The async shell's v-show hook can still be queued in this post-flush pass.
      void nextTick(() => {
        if (
          currentHandoff(scope, generation) &&
          appShell.value === shell &&
          !celebration.value &&
          (document.activeElement === previousFocus ||
            document.activeElement === document.body) &&
          !document.querySelector('dialog[open], [aria-modal="true"]')
        )
          if (!firstSteps || !shell.focusFirstSteps()) shell.focusNavigation();
      });
    }
  },
  { flush: "post" },
);
function ownsCloseRequest(scope: string): boolean {
  const current = state.value;
  return (
    alive &&
    !!scope &&
    (current?.mobile
      ? current.open.some((workspace) => workspace.id === scope)
      : current?.current?.id === scope)
  );
}
let skipPendingSyncFor: string | undefined;
let syncPublication = 0;
const syncClose = useSyncClose((scope, pending) => {
  void (async () => {
    await pendingAction;
    if (!ownsCloseRequest(scope)) return;
    if (pending) skipPendingSyncFor = scope;
    await run("close", scope);
  })();
});
const pendingSyncClose = syncClose.pending;
function requestExchangeClose(reply: ExchangeReply) {
  const { scope, status } = reply;
  if (
    !ownsCloseRequest(scope) ||
    !status?.knownPending ||
    status.phase === "paused"
  )
    return false;
  syncClose.requestExchange(scope, status, async () => {
    const check = await workspaceExchange(scope, {
      action:
        state.value?.mobile && state.value.current?.id !== scope
          ? "syncForClose"
          : "syncNow",
    });
    return ownsCloseRequest(scope) && check.scope === scope
      ? check.status
      : null;
  });
  return true;
}
watch(workspaceScope, () => {
  syncClose.cancel();
  skipPendingSyncFor = undefined;
});
async function continueClose(scope: string): Promise<void> {
  if (!state.value?.ready) await refresh();
  if (ownsCloseRequest(scope)) await run("close", scope);
}
async function closeLoginWorkspace(scope: string): Promise<void> {
  if (closingLogin.value || !ownsCloseRequest(scope)) return;
  closingLogin.value = true;
  try {
    await setup.value?.cancelAndWait();
    await onboarding.value?.cancelAndWait();
    await pendingAction;
    if (ownsCloseRequest(scope)) await run("close", scope);
  } catch {
    error.value = "navigation.signInCouldNotBeStoppedKeepThisWorkspace";
    await invoke("ai_cancel_close", { scope }).catch(() => {});
  } finally {
    closingLogin.value = false;
  }
}
async function closeWorkspace(): Promise<void> {
  const scope = state.value?.current?.id;
  if (!scope) return;
  await run("close", scope);
}
async function cancelClose(): Promise<void> {
  if (stoppingClose.value) return;
  const scope = closeScope;
  if (scope) await invoke("ai_cancel_close", { scope });
  skipPendingSyncFor = undefined;
  closeScope = undefined;
  closeDialog.value?.close();
}
async function abortAndClose(): Promise<void> {
  const scope = closeScope;
  if (!scope || stoppingClose.value) return;
  stoppingClose.value = true;
  try {
    const { abortClose } = await import("./plugins/process-lifecycle");
    await abortClose(scope);
    await saveChatDrafts(scope);
    closeScope = undefined;
    closeDialog.value?.close();
    await run("close", scope);
  } catch {
    error.value =
      "navigation.saveTheConversationBeforeClosingReturnToTheWorkspace";
    stoppingClose.value = false;
    await cancelClose();
  } finally {
    stoppingClose.value = false;
  }
}
function currentHandoff(scope: string, generation: number) {
  return (
    alive &&
    generation === handoffGeneration &&
    state.value?.current?.id === scope &&
    !state.value.onboarding
  );
}
async function enterOnboardingApp(
  record: OnboardingRecord | undefined,
  firstEntry: boolean,
) {
  const scope = state.value?.current?.id;
  if (!scope || (record && !record.instructionRevision)) return;
  if (celebration.value?.scope === scope) return;
  const generation = ++handoffGeneration;
  const showCelebration = firstEntry;
  if (showCelebration) {
    try {
      await import("./onboarding/SetupFinale.vue");
    } catch (cause) {
      error.value = cause;
      return;
    }
    if (
      !alive ||
      generation !== handoffGeneration ||
      state.value?.current?.id !== scope
    )
      return;
    celebration.value = {
      scope,
      record,
      generation,
      ready: false,
      finished: false,
      reveal: false,
      scale: 1.045,
    };
  }
  if (!(await run("ai-setup-done"))) {
    if (celebration.value?.generation === generation)
      celebration.value = undefined;
    return;
  }
  await nextTick();
  if (!currentHandoff(scope, generation)) {
    if (celebration.value?.generation === generation)
      celebration.value = undefined;
    return;
  }
  developmentHandoffFailed.value = false;
  if (record) readyForCelebration(generation);
  try {
    layoutRuntime ??= await import("./layout/runtime");
    const ui = layoutRuntime.workspaceUi(scope);
    await ui.session.load();
    if (!currentHandoff(scope, generation)) return;
    const layout = ui.session.state.document?.layout;
    await refreshWorkspaceChats(scope);
    if (!currentHandoff(scope, generation)) return;
    if (record?.conversationId || (!record && firstEntry)) {
      const isCurrent = () =>
        currentHandoff(scope, generation) &&
        ui.session.state.document?.layout === layout;
      if (!isCurrent()) return;
      try {
        const target = record?.conversationId
          ? ({
              kind: "conversation",
              conversationId: record.conversationId,
            } as const)
          : ({
              kind: "new-conversation",
              conversationId: await workspaceConversations(scope).create(),
            } as const);
        if (target.conversationId && isCurrent()) {
          await ui.coordinator.open(
            { kind: target.kind, conversationId: target.conversationId },
            undefined,
            { isCurrent },
          );
        }
      } catch (cause) {
        if (!isCurrent()) return;
        throw cause;
      }
      await ui.session.flush();
    }
    if (!currentHandoff(scope, generation)) return;
    if (!record) readyForCelebration(generation);
    if (!showCelebration && record)
      await dispatchDevelopments(scope, record, generation);
  } catch (cause) {
    if (!currentHandoff(scope, generation)) return;
    celebration.value = undefined;
    error.value = cause;
  }
}
function readyForCelebration(generation: number) {
  if (celebration.value?.generation !== generation) return;
  celebration.value.ready = true;
  if (celebration.value.finished) void finishCelebration();
}
function enterFirstDay(firstEntry: boolean) {
  return enterOnboardingApp(undefined, firstEntry);
}
async function finishOnboarding(record: OnboardingRecord) {
  const scope = state.value?.current?.id;
  if (!scope || record.step !== "complete") return;
  const firstEntry = !record.entered;
  const { enterSetupApp } = await import("./onboarding/agent");
  await enterSetupApp(scope);
  if (state.value?.current?.id !== scope) return;
  const current = setupProgress.value?.state.record;
  if (current) await enterOnboardingApp(structuredClone(current), firstEntry);
}
watch(
  () => [workspaceScope.value, setupRecord.value?.step] as const,
  ([scope, step], [previousScope, previousStep]) => {
    if (
      scope &&
      scope === previousScope &&
      !state.value?.onboardingFlow &&
      !celebration.value &&
      previousStep &&
      previousStep !== "complete" &&
      step === "complete" &&
      setupRecord.value &&
      !setupRecord.value.entered
    )
      void finishOnboarding(structuredClone(setupRecord.value)).catch(
        (cause) => {
          error.value = cause;
        },
      );
  },
);
async function finishCelebration() {
  const pending = celebration.value;
  if (!pending) return;
  pending.finished = true;
  if (
    !pending.ready ||
    !appShell.value ||
    !currentHandoff(pending.scope, pending.generation)
  )
    return;
  celebrationFocus = { scope: pending.scope, firstSteps: !pending.record };
  celebration.value = undefined;
  if (pending.record)
    await dispatchDevelopments(
      pending.scope,
      pending.record,
      pending.generation,
    );
}
async function dispatchDevelopments(
  scope: string,
  record: OnboardingRecord,
  generation: number,
) {
  try {
    const { startSetupDevelopments } = await import("./onboarding/agent");
    if (!currentHandoff(scope, generation)) return;
    const failures = await startSetupDevelopments(scope, record);
    if (currentHandoff(scope, generation))
      developmentHandoffFailed.value = !!failures?.length;
  } catch {
    if (currentHandoff(scope, generation))
      developmentHandoffFailed.value = true;
  }
}
async function checkPendingDevelopments(scope: string) {
  const generation = handoffGeneration;
  try {
    onboardingState ??= await import("./onboarding/session");
    const { pendingSetupDevelopments } = await import("./onboarding/agent");
    const pending = await pendingSetupDevelopments(scope);
    if (currentHandoff(scope, generation))
      developmentHandoffFailed.value = pending;
  } catch {
    if (currentHandoff(scope, generation))
      developmentHandoffFailed.value = true;
  }
}
async function retryDevelopmentHandoff() {
  const generation = ++handoffGeneration;
  const scope = state.value?.current?.id;
  if (!scope) return;
  try {
    onboardingState ??= await import("./onboarding/session");
    const session = onboardingState.onboardingSession(scope);
    await session.retry();
    if (!currentHandoff(scope, generation)) return;
    const record = session.state.record;
    if (record?.step !== "complete") {
      developmentHandoffFailed.value = false;
      return;
    }
    const { startSetupDevelopments } = await import("./onboarding/agent");
    if (!currentHandoff(scope, generation)) return;
    const failures = await startSetupDevelopments(scope, record);
    if (currentHandoff(scope, generation))
      developmentHandoffFailed.value = !!failures?.length;
  } catch {
    if (currentHandoff(scope, generation))
      developmentHandoffFailed.value = true;
  }
}
async function finishDeviceSetup(scope: string) {
  await pendingAction;
  if (
    alive &&
    state.value?.current?.id === scope &&
    state.value.deviceSetup &&
    !closingWorkspace.value
  )
    await run("ai-setup-done", scope);
}
async function finishSetup(): Promise<void> {
  settingsScope.value = "";
  if (state.value?.aiSetup) await run("ai-setup-done");
  if (state.value?.current) await refreshWorkspaceChats(state.value.current.id);
}
const entry = useTemplateRef<InstanceType<typeof WorkspaceEntry>>("entry");
const openingError = shallowRef<{
  failures: { location?: Workspace; message: unknown }[];
  restoreSaveError?: string;
  folderError?: unknown;
}>();
const failedOpening = computed(() => {
  const failures = openingError.value?.failures;
  return failures?.length === 1 ? failures[0] : undefined;
});
const listedTarget = computed(() => {
  const location = failedOpening.value?.location;
  if (!location) return undefined;
  const snapshot = state.value;
  return (
    snapshot?.known.find((item) => item.id === location.id) ??
    snapshot?.open.find((item) => item.id === location.id)
  );
});
const openingMessage = computed(() => {
  if (!openingError.value) return "";
  const { failures, restoreSaveError, folderError } = openingError.value;
  const messages = failures.map(({ location, message }) =>
    location
      ? [
          t("workspace.nameLabel", { name: displayWorkspaceName(location) }),
          !state.value?.mobile &&
            t("files.pathLabel", { path: location.display }),
          localizeError(message),
        ]
          .filter(Boolean)
          .join("\n")
      : localizeError(message),
  );
  if (restoreSaveError)
    messages.push(
      localizeError(restoreSaveError),
      t("workspace.restoreMayRepeat"),
    );
  if (folderError) messages.push(localizeError(folderError));
  return messages.join("\n\n");
});
const accessTarget = computed(() => {
  const failure = failedOpening.value;
  if (!failure) return undefined;
  const code =
    failure.message instanceof Error
      ? failure.message.message
      : failure.message;
  if (
    code === "native.provider.access.grantAgain" ||
    code === "native.provider.access.lost" ||
    code === "native.provider.workspace.grantAgain"
  )
    return failure.location;
  return undefined;
});
async function dismissOpeningError() {
  openingError.value = undefined;
  await nextTick();
  entry.value?.focusOpenOrigin();
}
async function retryOpening() {
  const target = accessTarget.value ?? listedTarget.value;
  const command = accessTarget.value ? "regrant" : target ? "open" : "pick";
  openingError.value = undefined;
  if (await run(command, target?.id)) entryVisible.value = false;
  else if (!openingError.value) entry.value?.focusOpenOrigin();
}
const closeFailure = ref("");
const restartingForUpdate = ref(false);
function showUpdateRestart(token: string): void {
  restartingForUpdate.value = true;
  // Allow the panel to paint before the host closes the window.
  requestAnimationFrame(() => {
    requestAnimationFrame(() => {
      if (alive)
        void invoke("updates_restart_presented", { token }).catch(() => {});
    });
  });
}
const migrating = ref(false);
const showMigration = computed(
  () =>
    migrating.value &&
    !error.value &&
    (!state.value?.error || workspaceAction.value === "reload"),
);
const progressDetail = computed(() => {
  if (restartingForUpdate.value) return t("updates.restartingDetail");
  if (showMigration.value) return t("workspace.updateDuration");
  return "";
});
const workspaceProgress = computed(() => {
  if (restartingForUpdate.value) return t("updates.restarting");
  if (showMigration.value) return t("workspace.updatingWorkspace");
  if (closingWorkspace.value) return t("workspace.closingWorkspace");
  if (!entry.value || creationClock.active.value) return "";
  switch (workspaceAction.value) {
    case "pick":
    case "open":
      return t("workspace.openingWorkspace");
    case "create":
      return t("workspace.creatingWorkspace");
    case "remove":
      return t("workspace.removingFromList");
    case "regrant":
      return t("workspace.restoringAccess");
    case "quit":
      return t("workspace.quittingSituate");
    case "background":
      return t("workspace.movingToBackground");
    default:
      return "";
  }
});
const fileLifecycle =
  useTemplateRef<InstanceType<typeof FileLifecycle>>("fileLifecycle");
const quitCancellationPending = ref(false);
const chatQuitPending = ref(false);
function idleForReturn(): boolean {
  return (
    !!state.value?.ready &&
    !state.value.error &&
    !error.value &&
    !openingError.value &&
    !closeFailure.value &&
    !dictation.busy &&
    !busy.value &&
    !workspaceProgress.value &&
    !closingWorkspace.value &&
    !celebration.value &&
    !localeSaving.value &&
    !appearanceSaving.value &&
    !recoveryPreparing.value &&
    !quitCancellationPending.value &&
    retainedWorkspaces().every(
      (session) =>
        !session.error &&
        Object.values(session.files).every(
          (file) => !file.dirty && !file.error,
        ),
    )
  );
}
observeReturnActivity(idleForReturn);
const lifecycle = new LifecycleCoordinator(
  () => fileLifecycle.value,
  (message) => {
    error.value = message;
  },
  (pending) => {
    quitCancellationPending.value = pending;
  },
  async (scopes?: readonly string[]) => {
    const owned =
      scopes ??
      (state.value?.mobile
        ? state.value.open.map((workspace) => workspace.id)
        : state.value?.current
          ? [state.value.current.id]
          : []);
    const { hasRunningProcesses } = await import("./plugins/process-lifecycle");
    if (await hasRunningProcesses(owned.map((id) => ({ id }))))
      throw new Error("native.ai.quit.responsesPending");
    await nextTick();
    if (
      !scopes ||
      (workspaceScope.value && scopes.includes(workspaceScope.value))
    )
      await onboarding.value?.flush();
    if (localeSaving.value) throw new Error("native.recovery.failed");
    if (
      !scopes ||
      (workspaceScope.value && scopes.includes(workspaceScope.value))
    )
      await flushAppearance();
    if (scopes) {
      for (const scope of scopes) {
        await onboardingState?.currentOnboarding(scope)?.flush();
        await saveChatDrafts(scope);
        await flushLayouts(scope);
      }
    } else {
      await onboardingState?.flushOnboarding();
      await saveChatDrafts();
      await flushLayouts();
    }
  },
  confirmDiscardDictation,
  () => idleForReturn() && automaticReady(),
);
const lifecycleListeners: UnlistenFn[] = [];
let stopRecoveryLifecycle: (() => void) | undefined;
const workspaceRenderEpoch = ref(0);
async function revealErrorRepair(
  scope: string,
  conversationId: string,
): Promise<void> {
  if (state.value?.current?.id !== scope || !appShell.value)
    throw new Error("plugins.workspaceUnavailable");
  await appShell.value.revealConversation(conversationId);
}
async function refreshAfterRecovery(scopes: readonly string[]): Promise<void> {
  const retained = (state.value?.open ?? [])
    .map((workspace) => workspace.id)
    .filter((id) => !scopes.includes(id));
  closeChats(retained);
  layoutRuntime?.retainWorkspaceUi(retained);
  onboardingState?.retainOnboarding(retained);
  firstDayState?.closeFirstDay(retained);
  for (const session of retainedWorkspaces())
    if (scopes.includes(session.id)) releaseWorkspace(session);
  if (state.value?.current && scopes.includes(state.value.current.id))
    workspaceRenderEpoch.value++;
  await refresh();
  if (state.value?.current && scopes.includes(state.value.current.id))
    await Promise.all([reloadAppearance(), reloadLocale()]);
}
async function retryQuitCancellation(): Promise<void> {
  await lifecycle.retryCancellation();
  chatQuitPending.value = lifecycle.quitting;
  if (!quitCancellationPending.value) error.value = "";
}
let alive = true;
let revision = 0;
let latestRefresh = Promise.resolve();
let unlisten: UnlistenFn | undefined;
let unlistenClose: UnlistenFn | undefined;
let unlistenLoginClose: UnlistenFn | undefined;
let unlistenQuit: UnlistenFn | undefined;
let removeBack: (() => void) | undefined;
const resumeAccessScope = ref<string>();
async function workspaceUpdated(scope: string) {
  resumeAccessScope.value = scope;
  await refresh();
  await reloadAppearance();
  resumeAccessScope.value = undefined;
}
async function refresh(): Promise<void> {
  let pending = readWorkspaceSnapshot(++revision);
  latestRefresh = pending;
  for (;;) {
    await pending;
    if (!alive || pending === latestRefresh) return;
    pending = latestRefresh;
  }
}
async function readWorkspaceSnapshot(request: number): Promise<void> {
  try {
    const value = await snapshot({ takeFailures: true });
    // The native report is delivered once, even if a newer refresh supersedes this snapshot.
    if (alive && value.failures.length) {
      const { failures, restoreSaveError } = value;
      openingError.value = { failures, restoreSaveError };
    }
    if (alive && request === revision) {
      if (value.open.length) layoutRuntime ??= await import("./layout/runtime");
      if (value.current) {
        onboardingState ??= await import("./onboarding/session");
        firstDayState ??= await import("./onboarding/first-day");
      }
      if (!alive || request !== revision) return;
      if (state.value?.current?.id !== value.current?.id) {
        developmentHandoffFailed.value = false;
        celebration.value = undefined;
        celebrationFocus = undefined;
        handoffGeneration++;
      }
      setupProgress.value =
        value.current && !isIosProviderWorkspace(value.current.id)
          ? onboardingState?.onboardingSession(value.current.id)
          : undefined;
      const progress = setupProgress.value;
      void progress?.load().catch((cause) => {
        if (alive && setupProgress.value === progress) error.value = cause;
      });
      if (value.current && value.workspaceContextPath)
        workspaceSession(value.current.id).aboutPath =
          value.workspaceContextPath;
      state.value = value;
      if (progress && value.current && !value.onboarding && !value.deviceSetup)
        void checkPendingDevelopments(value.current.id);
      retainDiagnostics(
        value.mobile
          ? value.open.map((workspace) => workspace.id)
          : value.current
            ? [value.current.id]
            : [],
      );
      retainIncidentScopes(value.open.map((workspace) => workspace.id));
      closeChats(value.open.map((workspace) => workspace.id));
      onboardingState?.retainOnboarding(
        value.open.map((workspace) => workspace.id),
      );
      layoutRuntime?.retainWorkspaceUi(
        value.open.map((workspace) => workspace.id),
      );
      firstDayState?.closeFirstDay(value.open.map((workspace) => workspace.id));
    }
  } catch (e) {
    if (alive && request === revision) error.value = e;
  }
}
const run: RunAction = async (command, id, name, accent) => {
  if (busy.value) return false;
  if (command === "close" && id && !state.value?.ready) {
    await refresh();
    if (!state.value?.ready) return false;
  }
  const ownsClosingFiles =
    command === "close" &&
    !!id &&
    (!!state.value?.mobile || state.value?.current?.id === id);
  const logger = diagnosticsFor(
    (
      state.value?.mobile
        ? state.value.open.some((workspace) => workspace.id === id)
        : state.value?.current?.id === id
    )
      ? id
      : undefined,
  );
  const diagnosticAction = {
    entry: "navigate",
    create: "create",
    pick: "open",
    open: "open",
    showFolder: "navigate",
    remove: "delete",
    close: "close",
    regrant: "connect",
    reload: "retry",
    background: "navigate",
    quit: "stop",
    "ai-setup-done": "connect",
  }[command];
  const context = logger.action(diagnosticAction, "button", "workspace");
  const operation = logger.operation(
    "workspace",
    diagnosticAction,
    "workspace",
    context,
  );
  const creationSource =
    command === "create" ? state.value?.current?.id : undefined;
  const focusBeforeClose = command === "close" ? document.activeElement : null;
  const shellBeforeClose = appShell.value;
  workspaceAction.value = command;
  let finish!: () => void;
  pendingAction = new Promise((resolve) => {
    finish = resolve;
  });
  error.value = "";
  try {
    if (!(await lifecycle.reconcile())) {
      operation.finish("rejected", "unavailable");
      return false;
    }
    const skipPendingSync = ownsClosingFiles && skipPendingSyncFor === id;
    if (
      ownsClosingFiles &&
      !skipPendingSync &&
      supportsWorkspaceSync(id, state.value?.mobile)
    ) {
      const observedPublication = syncPublication;
      const sync = await workspaceSyncSetup(id!, { action: "status" }).catch(
        () => null,
      );
      const linked =
        sync?.kind === "status" &&
        (sync.status === "published" || sync.status === "linked");
      if (linked) {
        const exchange = await workspaceExchange(id!, {
          action: "status",
        }).catch(() => null);
        if (exchange?.scope === id && requestExchangeClose(exchange)) {
          operation.finish("rejected", "unavailable");
          return false;
        }
      } else if (
        sync?.kind === "status" &&
        sync.transfer &&
        ownsCloseRequest(id!) &&
        observedPublication === syncPublication
      ) {
        syncClose.request(id!, sync.transfer);
        operation.finish("rejected", "unavailable");
        return false;
      }
    }
    if (ownsClosingFiles) {
      const { prepareClose } = await import("./plugins/process-lifecycle");
      const processes = await prepareClose(id!);
      if (!alive || (!state.value?.mobile && state.value?.current?.id !== id)) {
        await invoke("ai_cancel_close", { scope: id });
        operation.finish("cancelled", "cancelled");
        return false;
      }
      const chat = workspaceChatActivity(id!);
      if (processes || chat.running || chat.selectingModel) {
        void showCloseDialog(id, processes);
        operation.finish("rejected", "unavailable");
        return false;
      }
    }
    await flushAppearance();
    if (ownsClosingFiles) {
      await nextTick();
      await onboarding.value?.flush();
      await onboardingState?.onboardingSession(id!).flush();
      await saveChatDrafts(id);
      await flushLayouts(id);
    }
    if (command === "create") {
      await loadOnboardingHost();
      creationAccent.value = accent;
      creationPending.value = true;
    }
    const outcome = ownsClosingFiles
      ? await lifecycle.close(id!, () =>
          skipPendingSync
            ? action(command, id, name, undefined, true)
            : action(command, id, name),
        )
      : (await action(command, id, name, accent))
        ? "closed"
        : "deferred";
    if (outcome === "cancelled") {
      if (skipPendingSyncFor === id) skipPendingSyncFor = undefined;
      operation.finish("cancelled", "cancelled");
      if (id && ownsCloseRequest(id)) {
        try {
          await invoke("ai_cancel_close", { scope: id });
        } catch {
          error.value =
            "navigation.theCloseDecisionCouldNotBeCancelledKeepThis";
        }
      }
      return false;
    }
    const changed = outcome === "closed";
    if (command === "showFolder" && openingError.value?.folderError) {
      openingError.value = { ...openingError.value, folderError: undefined };
    }
    if (changed && skipPendingSyncFor === id) skipPendingSyncFor = undefined;
    if (changed && command === "create") {
      entryVisible.value = false;
    }
    operation.finish(changed ? "success" : "rejected");
    await refresh();
    if (
      changed &&
      creationPending.value &&
      state.value?.onboarding &&
      state.value.current?.id !== creationSource
    )
      await leaveCreation();
    return changed;
  } catch (e) {
    operation.finish("failure", "unknown");
    if (command === "close" && id && ownsCloseRequest(id)) {
      skipPendingSyncFor = undefined;
      await invoke("ai_cancel_close", { scope: id }).catch(() => {});
    }
    if (command === "showFolder" && openingError.value) {
      openingError.value = { ...openingError.value, folderError: e };
    } else if (
      command === "open" ||
      command === "pick" ||
      command === "regrant"
    ) {
      const location =
        state.value?.known.find((item) => item.id === id) ??
        state.value?.open.find((item) => item.id === id);
      openingError.value = { failures: [{ location, message: e }] };
    } else error.value = e;
    return false;
  } finally {
    creationPending.value = false;
    creationAccent.value = undefined;
    workspaceAction.value = undefined;
    pendingAction = undefined;
    finish();
    if (focusBeforeClose instanceof HTMLElement) {
      void nextTick(() => {
        if (
          !alive ||
          busy.value ||
          document.activeElement !== document.body ||
          document.querySelector("dialog[open]")
        )
          return;
        focusBeforeClose.focus({ preventScroll: true });
        if (
          appShell.value === shellBeforeClose &&
          document.activeElement === document.body
        )
          appShell.value?.focusNavigation();
      });
    }
  }
};
async function showEntry(): Promise<void> {
  if (state.value?.mobile) {
    try {
      await flushAppearance();
      entryVisible.value = true;
    } catch (failure) {
      error.value = failure;
    }
  } else await run("entry");
}
function createReplacementWorkspace() {
  replacementCreation.value = true;
  entryVisible.value = true;
}
async function backToWorkspace(): Promise<void> {
  entryVisible.value = false;
  error.value = "";
  await nextTick();
  appShell.value?.focusNavigation();
}
function nativeBack(): void {
  const input = document.activeElement;
  // Android consumes Back while the IME is open, before this callback is delivered.
  if (input instanceof HTMLInputElement || input instanceof HTMLTextAreaElement)
    input.blur();
  const dialog = Array.from(
    document.querySelectorAll<HTMLDialogElement>("dialog[open]"),
  ).pop();
  const popup = Array.from(
    (dialog ?? document).querySelectorAll<HTMLElement>("[popover]"),
  )
    .reverse()
    .find(
      (element) =>
        element.matches(":popover-open") &&
        !element.closest("dialog:not([open])"),
    );
  if (popup) {
    popup.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
    return;
  }
  if (dialog) {
    dialog.dispatchEvent(new Event("cancel", { cancelable: true }));
    return;
  }
  if (closingWorkspace.value || entry.value?.back() || appShell.value?.back())
    return;
  void run("background");
}
function preventFileDropNavigation(event: DragEvent) {
  if (event.dataTransfer?.types.includes("Files")) event.preventDefault();
}
function routeFileDrop({
  payload,
}: {
  payload: { id: string; x: number; y: number };
}) {
  const target = document.elementFromPoint(payload.x, payload.y);
  if (target?.closest('dialog, [aria-modal="true"]')) return;
  target
    ?.closest(".chat-pane")
    ?.dispatchEvent(new CustomEvent("chat-file-drop", { detail: payload.id }));
}
onMounted(async () => {
  lifecycleListeners.push(listenForSounds());
  window.addEventListener("dragover", preventFileDropNavigation, true);
  window.addEventListener("drop", preventFileDropNavigation, true);
  if (!isTauri()) {
    error.value = "navigation.openSituateInTheInstalledAppToChooseAnd";
    return;
  }
  try {
    const stop = await listen("workspaces-changed", () => {
      void refresh();
    });
    if (!alive) {
      stop();
      return;
    }
    unlisten = stop;
    let migrationChanged = false;
    const stopMigration = await listenInWindow<boolean>(
      "workspace-migration",
      ({ payload }) => {
        migrationChanged = true;
        migrating.value = payload;
      },
    );
    if (!alive) {
      stopMigration();
      return;
    }
    lifecycleListeners.push(stopMigration);
    // Restoration can start before this webview subscribes, while snapshot() is blocked.
    void invoke<boolean>("workspace_migrating").then(
      (active) => {
        if (alive && !migrationChanged) migrating.value = active;
      },
      (cause) => captureIncident("resource", cause, undefined, false),
    );
    const stopClose = await listenInWindow<{
      scope: string;
      processes: boolean;
    }>("ai-close-requested", ({ payload }) => {
      if (payload && ownsCloseRequest(payload.scope))
        void showCloseDialog(payload.scope, payload.processes);
    });
    if (!alive) {
      stopClose();
      return;
    }
    unlistenClose = stopClose;
    const stopLoginClose = await listenInWindow<string>(
      "ai-login-close-requested",
      ({ payload }) => {
        if (typeof payload === "string") void closeLoginWorkspace(payload);
      },
    );
    if (!alive) {
      stopLoginClose();
      return;
    }
    unlistenLoginClose = stopLoginClose;
    const stopQuit = await listen<string>("ai-quit-blocked", (event) => {
      error.value = event.payload;
    });
    if (!alive) {
      stopQuit();
      return;
    }
    unlistenQuit = stopQuit;
    const stopFileDrop = await listenInWindow("chat-file-drop", routeFileDrop);
    if (!alive) {
      stopFileDrop();
      return;
    }
    lifecycleListeners.push(stopFileDrop);
    for (const [name, callback] of [
      [
        "workspace-sync-runtime-close-requested",
        (reply: ExchangeReply) => {
          if (reply.status === null && ownsCloseRequest(reply.scope))
            syncClose.requestUnavailable(reply.scope);
          else requestExchangeClose(reply);
        },
      ],
      [
        exchangeChanged,
        ({ scope, status }: ExchangeReply) => {
          if (ownsCloseRequest(scope)) syncClose.exchangeChanged(scope, status);
        },
      ],
    ] as const) {
      const stop = await listenInWindow<ExchangeReply>(name, ({ payload }) =>
        callback(payload),
      );
      if (!alive) {
        stop();
        return;
      }
      lifecycleListeners.push(stop);
    }
    for (const [name, callback] of [
      [
        "workspace-sync-close-requested",
        ({ scope, transfer }: TransferEvent) => {
          if (!transfer || !ownsCloseRequest(scope)) return;
          syncClose.request(scope, transfer);
          void workspaceSyncSetup(scope, { action: "status" })
            .then((reply) => {
              if (!ownsCloseRequest(scope) || reply.kind !== "status") return;
              if (reply.status === "published") syncClose.published(scope);
              else if (reply.transfer) syncClose.update(scope, reply.transfer);
            })
            .catch(() => {});
        },
      ],
      [
        "workspace-sync-transfer",
        ({ scope, transfer }: TransferEvent) => {
          if (ownsCloseRequest(scope)) syncClose.update(scope, transfer);
        },
      ],
    ] as const) {
      const stop = await listenInWindow<TransferEvent>(name, ({ payload }) =>
        callback(payload),
      );
      if (!alive) {
        stop();
        return;
      }
      lifecycleListeners.push(stop);
    }
    for (const [name, callback, subscribe = listenInWindow] of [
      [
        "mouse-history",
        (direction: string) => {
          if (direction === "back" || direction === "forward")
            appShell.value?.mouseHistory(direction === "back" ? -1 : 1);
        },
      ],
      [
        "workspace-sync-published",
        (scope: string) => {
          if (ownsCloseRequest(scope)) {
            syncPublication++;
            syncClose.published(scope);
          }
        },
      ],
      [
        "ai-models-changed",
        (scope: string) => {
          const active = state.value?.current?.id;
          if (active && (!scope || active === scope))
            void refreshWorkspaceChats(active);
        },
      ],
      [
        "workspace-content-changed",
        (scope: string) => {
          if (state.value?.open.some((workspace) => workspace.id === scope))
            workspaceSession(scope).contentRevision++;
        },
      ],
      [
        "ai-conversations-changed",
        (scope: string) => {
          if (state.value?.current?.id === scope)
            void workspaceConversations(scope).refresh();
        },
      ],
      [
        "ai-conversation-activity-changed",
        (scope: string) => {
          if (state.value?.current?.id === scope)
            void workspaceConversations(scope).refreshActivity();
        },
      ],
      [
        "workspace-close-failed",
        (message: string) => {
          closeFailure.value = message;
        },
      ],
      [
        "workspace-window-close-progress",
        (phase: string) => {
          if (phase === "started") nativeCloseRequests.value++;
          else if (phase === "settled" && nativeCloseRequests.value > 0)
            nativeCloseRequests.value--;
        },
      ],
      ["dictation-close-requested", continueClose],
      ["files-close-requested", continueClose],
      [
        "updates-quit-probe",
        (token: string) => {
          void answerQuitProbe(token, dictation.busy);
        },
        listen,
      ],
      [
        "updates-prepare-requested",
        (token: string) => {
          chatQuitPending.value = true;
          void lifecycle.prepareUpdate(token).finally(() => {
            chatQuitPending.value = lifecycle.quitting;
          });
        },
      ],
      ["updates-restarting", showUpdateRestart],
      [
        "updates-preparation-cancelled",
        (token: string) => {
          lifecycle.cancelUpdate(token);
          chatQuitPending.value = lifecycle.quitting;
        },
        listen,
      ],
      [
        "files-quit-requested",
        (token: string) => {
          chatQuitPending.value = true;
          void lifecycle.quit(token).finally(() => {
            chatQuitPending.value = lifecycle.quitting;
          });
        },
      ],
      [
        "files-quit-cancelled",
        (token: string) => {
          lifecycle.cancelQuit(token);
          chatQuitPending.value = lifecycle.quitting;
        },
        listen,
      ],
    ] as const) {
      const stopLifecycle = await subscribe<string>(name, (event) => {
        if (typeof event.payload === "string") void callback(event.payload);
      });
      if (!alive) {
        stopLifecycle();
        return;
      }
      lifecycleListeners.push(stopLifecycle);
    }
    try {
      stopRecoveryLifecycle = await installRecoveryLifecycle(
        lifecycle,
        refreshAfterRecovery,
      );
    } catch (cause) {
      captureIncident("resource", cause, undefined, false);
    }
    if (!alive) {
      stopRecoveryLifecycle?.();
      return;
    }
    void initializeUpdates();
    await initializeDictation();
    await refresh();
    if (/Android/iu.test(navigator.userAgent)) {
      const subscription = await onBackButtonPress(nativeBack);
      if (alive)
        removeBack = () => {
          void subscription.unregister();
        };
      else void subscription.unregister();
    }
  } catch (e) {
    error.value = e;
  }
});
onBeforeUnmount(() => {
  window.removeEventListener("dragover", preventFileDropNavigation, true);
  window.removeEventListener("drop", preventFileDropNavigation, true);
  stopDiagnostics();
  stopDictationListeners();
  stopUpdatesListeners();
  stopRecoveryLifecycle?.();
  firstDayState?.closeFirstDay([]);
  alive = false;
  revision++;
  unlisten?.();
  unlistenClose?.();
  unlistenLoginClose?.();
  unlistenQuit?.();
  lifecycleListeners.forEach((stop) => stop());
  removeBack?.();
});
</script>

<template>
  <RecoveryRoot :mobile="state?.mobile" :on-repair-opened="revealErrorRepair" />
  <ErrorDialog
    v-if="state?.ready && openingError"
    class="workspace-open-error"
    open
    :title="
      t(
        openingError.failures.length > 1
          ? 'navigation.someWorkspacesCouldntBeReopened'
          : 'workspace.couldntOpenTheWorkspace',
      )
    "
    :message="openingMessage"
    @dismiss="dismissOpeningError"
  >
    <template #actions>
      <SituateButton
        v-if="listedTarget && !state.mobile && !accessTarget"
        variant="secondary"
        :disabled="busy"
        @click="run('showFolder', listedTarget.id)"
      >
        {{ t("workspace.showFolder") }}
      </SituateButton>
      <SituateButton
        v-if="failedOpening"
        :disabled="busy"
        @click="retryOpening"
      >
        {{ t(accessTarget ? "workspace.grantAccess" : "navigation.retry") }}
      </SituateButton>
    </template>
  </ErrorDialog>
  <ErrorDialog
    v-if="closeFailure"
    open
    :message="localizeError(closeFailure)"
    @dismiss="closeFailure = ''"
  />
  <div
    ref="creationRoot"
    class="application"
    :class="{ 'application-recovery': recoveryMode() }"
  >
    <aside
      v-if="recoveryMode()"
      class="recovery-notice"
      role="status"
      :inert="!!workspaceProgress"
    >
      <strong>{{ t("recovery.active") }}</strong>
      <span>{{ t("recovery.exitHelp") }}</span>
      <SituateButton
        v-if="state?.current"
        variant="secondary"
        size="small"
        :disabled="resumingPlugins"
        @click="resumeAllPlugins"
        >{{ t("recovery.resumeAll") }}</SituateButton
      >
      <SituateButton
        v-if="workspaceScope"
        variant="ghost"
        size="small"
        @click="appShell?.showPlugins()"
        >{{ t("recovery.manage") }}</SituateButton
      >
      <span v-if="recoveryError" role="alert">{{
        localizeError(recoveryError)
      }}</span>
    </aside>
    <SituateScrollbars />
    <FileLifecycle ref="fileLifecycle" />
    <SituateDialog
      v-if="entryAnalyticsOpen"
      :open="true"
      aria-labelledby="entry-analytics-title"
      @cancel.prevent="entryAnalyticsOpen = false"
    >
      <template #header>
        <h2 id="entry-analytics-title">{{ t("settings.analytics.title") }}</h2>
      </template>
      <AnalyticsSettings />
      <template #actions>
        <SituateButton variant="secondary" @click="entryAnalyticsOpen = false">
          {{ t("settings.analytics.close") }}
        </SituateButton>
      </template>
    </SituateDialog>
    <UpdateNotice
      v-if="
        updates.supported &&
        !restartingForUpdate &&
        state?.ready &&
        (!state.current ||
          entryVisible ||
          state.aiSetup ||
          settingsScope === state.current.id ||
          appShell)
      "
      :inert="!!workspaceProgress"
      @open="showUpdates"
    />
    <SituateDialog
      v-if="globalUpdatesOpen && updates.supported"
      :open="true"
      aria-labelledby="global-updates-title"
      @cancel.prevent="globalUpdatesOpen = false"
    >
      <template #header
        ><h2 id="global-updates-title">{{ t("updates.title") }}</h2></template
      >
      <UpdateSettings />
      <template #actions
        ><SituateButton
          variant="secondary"
          @click="globalUpdatesOpen = false"
          >{{ t("updates.close") }}</SituateButton
        ></template
      >
    </SituateDialog>
    <DictationConfirmation v-if="confirmation" />
    <aside
      v-if="quitCancellationPending"
      class="workspace-notice"
      role="alert"
      :inert="!!workspaceProgress"
    >
      <span>{{ t("files.quitCancellationPending") }}</span>
      <SituateButton
        variant="secondary"
        size="small"
        type="button"
        @click="retryQuitCancellation"
      >
        {{ t("files.retryQuitCancellation") }}
      </SituateButton>
    </aside>
    <section
      v-if="!state?.ready || state.error"
      v-show="!progressDetail"
      class="startup"
      :inert="closingWorkspace"
      aria-labelledby="startup-title"
    >
      <h1 id="startup-title">{{ t("navigation.situate") }}</h1>
      <p v-if="state?.error || error" role="alert">
        {{ localizeError(state?.error || error) }}
      </p>
      <SituateLoading
        v-else-if="!progressDetail"
        placement="inline"
        pending
        :label="t('navigation.openingWorkspaces')"
      />
      <SituateButton
        variant="secondary"
        size="small"
        v-if="isTauri() && (error || state?.error)"
        type="button"
        :disabled="busy"
        @click="state?.error ? run('reload') : refresh()"
      >
        {{ t("navigation.retry") }}
      </SituateButton>
    </section>
    <WorkspaceEntry
      v-else-if="creationPending || !state.current || entryVisible"
      ref="entry"
      :inert="recoveryPreparing || busy || closingWorkspace"
      :state="state"
      :run="run"
      :busy="busy"
      :error="error"
      :begin-creation="replacementCreation"
      @creation-started="replacementCreation = false"
      @back="backToWorkspace"
      @opened="entryVisible = false"
      @analytics="entryAnalyticsOpen = true"
    />
    <OnboardingHost
      v-else-if="!celebration && (state.onboarding || state.deviceSetup)"
      ref="onboarding"
      :inert="recoveryPreparing || closingWorkspace"
      :key="`${state.current.id}:${workspaceRenderEpoch}`"
      :scope="state.current.id"
      :workspace-path="state.current.display"
      :flow="state.onboarding ? state.onboardingFlow : 'device'"
      @device-done="finishDeviceSetup"
      :notice="error"
      :workspace-name="displayWorkspaceName(state.current)"
      @enter="enterOnboardingApp"
      @enter-first-day="enterFirstDay"
      :resume-access="resumeAccessScope === state.current.id"
      @workspace-updated="workspaceUpdated"
      @create-workspace="createReplacementWorkspace"
      @dismiss-notice="error = undefined"
      @workspaces="showEntry"
    />
    <AiSetup
      v-else-if="
        !celebration && (state.aiSetup || settingsScope === state.current.id)
      "
      ref="setup"
      :inert="recoveryPreparing || closingWorkspace"
      :key="`${state.current.id}:${workspaceRenderEpoch}`"
      :scope="state.current.id"
      :workspace-name="displayWorkspaceName(state.current)"
      :created="state.aiSetup"
      :notice="error"
      @done="finishSetup"
    />
    <template v-else-if="!state.onboarding">
      <div
        v-if="developmentHandoffFailed && !celebration"
        :inert="closingWorkspace"
        class="workspace-notice"
        role="alert"
      >
        <span>{{ t("chat.developmentUnavailable") }}</span>
        <SituateButton @click="retryDevelopmentHandoff">{{
          t("navigation.retry")
        }}</SituateButton>
      </div>
      <div
        v-if="!celebration && error"
        :inert="closingWorkspace"
        class="workspace-notice"
      >
        <span role="status">{{ localizeError(error) }}</span>
        <SituateButton
          variant="ghost"
          size="small"
          type="button"
          class="text-action"
          @click="showEntry"
        >
          {{ t("navigation.review") }}
        </SituateButton>
      </div>
      <AppShell
        :key="`${state.current.id}:${workspaceRenderEpoch}`"
        ref="appShell"
        v-show="!celebration || celebration.reveal"
        :style="
          celebration ? { transform: `scale(${celebration.scale})` } : undefined
        "
        :aria-hidden="celebration ? true : undefined"
        :diagnostics-paused="
          busy ||
          closingWorkspace ||
          chatQuitPending ||
          recoveryPreparing ||
          !!celebration
        "
        :inert="
          busy ||
          closingWorkspace ||
          chatQuitPending ||
          recoveryPreparing ||
          celebration?.scope === state.current.id
        "
        :workspace-name="displayWorkspaceName(state.current)"
        :open-workspaces="state.open"
        :current-workspace-id="state.current.id"
        :mobile="state.mobile"
        :appearance="appearanceSnapshot"
        :selected-theme="theme"
        :accent="accent"
        :appearance-loading="appearanceLoading"
        :appearance-saving="appearanceSaving"
        :appearance-error="appearanceError"
        @accent="updateAccent"
        @theme="updateAccent(accent, $event)"
        @retry-appearance="reloadAppearance()"
        :localization="localeSnapshot"
        :localization-loading="localeLoading"
        :localization-saving="localeSaving"
        :localization-error="localeError"
        @preferences="updateLocale"
        @retry-localization="reloadLocale"
        @workspaces="showEntry"
        @close-workspace="closeWorkspace"
        @open-workspace="run('open', $event)"
        @connect="settingsScope = state.current.id"
      >
      </AppShell>
    </template>
    <SetupFinale
      v-if="celebration && state?.current?.id === celebration.scope"
      :workspace-name="displayWorkspaceName(state.current)"
      :ready="celebration.ready && !!appShell"
      @presentation="celebration && Object.assign(celebration, $event)"
      @finished="finishCelebration"
    />
    <div
      class="workspace-progress"
      :class="{
        'workspace-closing': closingWorkspace,
        'workspace-restarting': restartingForUpdate,
      }"
      :data-pending="!!workspaceProgress || null"
    >
      <div
        class="workspace-progress__panel"
        :class="{ 'workspace-progress__panel--detailed': !!progressDetail }"
        aria-live="polite"
        aria-atomic="true"
      >
        <SituateLoading
          role="presentation"
          :label="workspaceProgress"
          :pending="!!workspaceProgress"
          :immediate="!!progressDetail || closingWorkspace"
        />
        <p v-if="progressDetail">{{ progressDetail }}</p>
      </div>
    </div>
    <SyncCloseDialog
      v-if="pendingSyncClose"
      :phase="pendingSyncClose.phase"
      :transfer="
        pendingSyncClose.kind === 'setup'
          ? pendingSyncClose.transfer
          : undefined
      "
      :exchange="
        pendingSyncClose.kind === 'exchange'
          ? pendingSyncClose.exchange
          : undefined
      "
      :unavailable="pendingSyncClose.kind === 'unavailable'"
      @choose="syncClose.choose"
    />
    <WorkspaceCloseDialog
      v-if="closeDialogNeeded"
      ref="closeDialogControl"
      :selecting-model="closingModel"
      :busy="stoppingClose"
      @cancel="cancelClose"
      @abort="abortAndClose"
    />
  </div>
</template>

<style scoped>
.workspace-open-error :deep(p) {
  white-space: pre-line;
  overflow-wrap: anywhere;
  user-select: text;
}
.workspace-progress[data-pending] {
  position: fixed;
  inset: 0;
  z-index: 4;
  display: grid;
  place-items: center;
  padding: var(--situate-space-4);
}
.workspace-progress.workspace-restarting {
  background: var(--situate-surface);
}
.workspace-progress:has(.situate-loading:not(:empty))::before {
  content: "";
  position: absolute;
  inset: 0;
  z-index: -1;
  background: color-mix(in srgb, var(--situate-ink) 35%, transparent);
}
.workspace-progress__panel:has(.situate-loading:not(:empty)) {
  min-inline-size: 0;
  padding-inline: var(--situate-space-2);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-space-4);
  background: var(--situate-surface);
  box-shadow: var(--situate-shadow-popover);
}
.workspace-progress__panel--detailed {
  max-inline-size: min(100%, 22.5rem);
  text-align: center;
  text-wrap: balance;
  overflow-wrap: anywhere;
}
.workspace-progress__panel--detailed .situate-loading[data-pending] {
  block-size: auto;
  padding-block: var(--situate-space-6) var(--situate-space-1);
  color: var(--situate-ink);
  font-size: var(--situate-text-body);
  font-weight: var(--situate-weight-emphasis);
}
.workspace-progress__panel--detailed p {
  margin: 0;
  padding: 0 var(--situate-space-4) var(--situate-space-6);
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
}
:global(body:has(:modal) .workspace-progress[data-pending]) {
  display: none;
}
@media (prefers-reduced-motion: no-preference) {
  .workspace-progress[data-pending]:not(.workspace-restarting)::before {
    animation: workspace-scrim-in var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
  @keyframes workspace-scrim-in {
    from {
      opacity: 0;
    }
  }
}
.application {
  height: 100%;
}
.application-recovery {
  display: flex;
  flex-direction: column;
}
.application-recovery > :deep(.app-shell) {
  height: auto;
}
.recovery-notice {
  flex-shrink: 0;
  display: flex;
  flex-wrap: wrap;
  gap: var(--situate-space-1) var(--situate-space-3);
  padding: var(--situate-space-2) var(--situate-space-4);
  border-bottom: 1px solid var(--situate-line);
  background: var(--situate-surface);
  font-size: var(--situate-text-caption);
}
.startup {
  padding: max(24px, env(safe-area-inset-top)) 18px
    max(24px, var(--app-safe-area-bottom, env(safe-area-inset-bottom)));
  max-width: 640px;
  max-height: 100%;
  overflow: auto;
  margin: auto;
  overflow-wrap: anywhere;
}
.startup button {
  min-height: 48px;
}
.workspace-notice button {
  min-height: 48px;
  padding: var(--situate-space-2-5) var(--situate-space-3);
  border: 0;
  border-radius: var(--situate-radius-control);
  background: transparent;
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  text-align: left;
}
.workspace-notice {
  position: fixed;
  bottom: max(16px, var(--app-safe-area-bottom, env(safe-area-inset-bottom)));
  left: 16px;
  right: 16px;
  z-index: 3;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
  padding: var(--situate-space-3);
  background: var(--situate-paper);
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
}
</style>
