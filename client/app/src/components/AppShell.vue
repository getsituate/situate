<script setup lang="ts">
import { dictationSettingsRequested } from "../dictation/runtime";
import {
  t,
  localizeError,
  localizeProvidedText,
  type LocalizationSnapshot,
  type MessageKey,
  type Preferences,
} from "@situate/localization";
import {
  computed,
  shallowRef,
  defineAsyncComponent,
  nextTick,
  onBeforeUnmount,
  onMounted,
  provide,
  ref,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import {
  workspaceConversations,
  workspaceChat,
  discardUnsentChat,
} from "../ai/chat";
import { workspaceAiSettings } from "../ai/settings";
import { scheduleConversationPrefetch } from "../ai/conversation-prefetch";
import { investigationContext, type ActionIssue } from "../ai/chat-recovery";
import { captureReference } from "../files/reference-operations";
import AppSidebar from "./AppSidebar.vue";
import SyncIndicator from "../synchronization/SyncIndicator.vue";
import { useSyncSetupStatus } from "../synchronization/useSyncSetupStatus";
import SituateErrorScreen from "./SituateErrorScreen.vue";
import ErrorActions from "../errors/ErrorActions.vue";
import ErrorDialog from "../errors/ErrorDialog.vue";
import { recoveryState } from "../errors/runtime";
import {
  createIncidentHistory,
  useIncidentIndicator,
  type DiagnosticIncident,
} from "../diagnostics/incidents";
import {
  SituateDialog,
  SituateDialogActions,
  SituateButton,
  SituateIcon,
  SituateIconButton,
  SituateResizeHandle,
} from "@situate/ui";
import type { NavigationTicket } from "../layout/session";
import type { LayoutAction, LayoutActionResult } from "../layout/actions";
import { keyCombination } from "../layout/shortcut-keys";
import {
  viewActionId,
  type BuiltinActionId,
  type ShortcutAction,
} from "../layout/shortcuts";
import type { ActionSource } from "../layout/workspace-shortcuts";
import type { Accent, AppearanceSnapshot } from "../settings/accents";
import { themeDefaults } from "../settings/theme-tokens";
import { protectedThemeStyle } from "../settings/theme-context";
import { isIosProviderWorkspace, type Workspace } from "../workspaces/api";
import { workspaceUi } from "../layout/runtime";
import { MAX_OPEN_TABS, MAX_PANES_PER_TAB } from "../layout/limits";
import {
  selectedTab,
  tabHasActivity,
  type LayoutIntent,
  type Pane,
  type PaneAddress,
} from "../layout/model";
import {
  currentEntry,
  type PresentationValue,
  type ViewTarget,
} from "../layout/navigation";
import ViewHost from "../layout/ViewHost.vue";
import { guideNavigationKey } from "../user-guide/guide";
import {
  ensureFirstDayLoaded,
  startFirstStep,
  startFirstStepKey,
  type FirstStep,
} from "../onboarding/first-day";
import { supportsFirstDay } from "../onboarding/platform";
import GuideOverlay from "../onboarding/GuideOverlay.vue";
import {
  methodGuideStep,
  type MethodPhase,
} from "../onboarding/working-method-guide";
import {
  createWorkspaceContextChat,
  readWorkspaceDocument,
  workingMethodPath,
  workspaceContextTarget,
  type WorkspaceContextChat,
} from "../settings/workspace-context";
import { workspaceSession } from "../files/sessions";
import WorkspaceLoading from "../layout/components/WorkspaceLoading.vue";
const MailMigration = defineAsyncComponent(
  () => import("../plugins/MailMigration.vue"),
);
const PluginDeviceSetup = defineAsyncComponent(
  () => import("../plugins/PluginDeviceSetup.vue"),
);
const setupRequest = ref<{ scope: string; id?: string }>();
const WorkspaceLayout = defineAsyncComponent(
  () => import("../layout/components/WorkspaceLayout.vue"),
);
import {
  safeFileTarget,
  type FilePaneReference,
  type FilePaneIdentityChange,
} from "../files/presentation";

const props = defineProps<{
  workspaceName?: string;
  openWorkspaces?: Workspace[];
  currentWorkspaceId?: string;
  mobile?: boolean;
  diagnosticsPaused?: boolean;
  localization?: LocalizationSnapshot | null;
  localizationLoading?: boolean;
  localizationSaving?: boolean;
  localizationError?: MessageKey | "";
  appearance?: AppearanceSnapshot | null;
  selectedTheme?: string;
  accent?: Accent;
  appearanceLoading?: boolean;
  appearanceSaving?: boolean;
  appearanceError?: MessageKey | "";
}>();
const emit = defineEmits<{
  workspaces: [];
  closeWorkspace: [];
  openWorkspace: [id: string];
  connect: [];
  preferences: [value: Preferences];
  retryLocalization: [];
  accent: [value: Accent];
  theme: [key: string];
  retryAppearance: [];
}>();
const ui = computed(() =>
  props.currentWorkspaceId ? workspaceUi(props.currentWorkspaceId) : undefined,
);
const placementError = computed(() => {
  switch (ui.value?.coordinator.placementError) {
    case "tab_limit":
      return t("layoutUi.tabLimit", { count: MAX_OPEN_TABS });
    case "pane_limit":
      return t("layoutUi.paneLimit", { count: MAX_PANES_PER_TAB });
    case "target_unavailable":
    case "unavailable":
      return t("native.ai.chat.openFailed");
    default:
      return "";
  }
});
const themeOptions = computed(() => ui.value?.themes ?? []);
const themeAccent = computed(() => props.accent ?? "violet");
const activeTheme = computed(() =>
  themeOptions.value.find((option) => option.key === props.selectedTheme),
);
const baseThemeStyle = computed(() =>
  activeTheme.value ? themeDefaults(themeAccent.value) : undefined,
);
provide(protectedThemeStyle, baseThemeStyle);
const conversations = computed(() =>
  props.currentWorkspaceId && !isIosProviderWorkspace(props.currentWorkspaceId)
    ? workspaceConversations(props.currentWorkspaceId)
    : undefined,
);
const document = computed(() => ui.value?.session.state.document);
const activeTab = computed(() =>
  document.value ? selectedTab(document.value.layout) : undefined,
);
const activeEntry = computed(() => {
  const pane = activeTab.value?.panes.find(
    (pane) => pane.id === activeTab.value?.activePaneId,
  );
  return pane ? currentEntry(pane.navigation) : undefined;
});
const activeTarget = computed(() => activeEntry.value?.target);
const incidentHistory = createIncidentHistory();
const incidentIndicator = useIncidentIndicator(
  incidentHistory,
  () => !!document.value && !props.diagnosticsPaused,
);
const visibleIncident = computed(() =>
  recoveryState.page ? undefined : incidentIndicator.value,
);
const incidentRequest = ref<{
  entryId: string;
  incident: DiagnosticIncident;
}>();

async function reviewIncident() {
  const incident = visibleIncident.value;
  const owner = ui.value;
  if (!incident || !owner) return;
  const presentation = Object.freeze({});
  await open(
    { kind: "view", viewId: "settings", contentId: "incidents" },
    owner.session.capture(),
    presentation,
  );
  const entry = activeEntry.value;
  if (owner !== ui.value || entry?.presentation !== presentation) return;
  incidentRequest.value = { entryId: entry.id, incident };
}
const composerFocus = ref<string>();
const investigationFocus = ref<string>();
function clearComposerFocus(id: string) {
  if (composerFocus.value === id) composerFocus.value = undefined;
  if (investigationFocus.value === id) investigationFocus.value = undefined;
}
watch(
  activeTarget,
  (target) => {
    if (
      (target?.kind !== "new-conversation" &&
        target?.kind !== "conversation") ||
      target.conversationId !== composerFocus.value
    )
      composerFocus.value = undefined;
  },
  { flush: "sync" },
);
const viewChoices = computed(() =>
  (ui.value?.registry.browsableViews ?? [])
    .filter((view) => view.id !== "settings" && view.id !== "plugins")
    .map((view) => ({ id: view.id, title: view.title(), icon: view.icon })),
);
const media = window.matchMedia("(min-width: 1184px)");
const wide = ref(media.matches);
const sidebarCollapsed = ref(false);
const sidebarWidth = ref(300);
const sidebarId = useId();
const navigationOpen = ref(false);
const workspacePath = computed(() => {
  const workspace = props.openWorkspaces?.find(
    ({ id }) => id === props.currentWorkspaceId,
  );
  return workspace?.display;
});
const { sync, updateStatus: updateSyncStatus } = useSyncSetupStatus(
  () => props.currentWorkspaceId,
  () => !!props.mobile,
);
function showSettings(page?: "updates" | "dictation" | "sync") {
  return open({ kind: "view", viewId: "settings", contentId: page });
}
function showSettingsOverview(pane: Pane, ticket: NavigationTicket) {
  const { entries, cursor } = pane.navigation;
  const previous = entries[cursor - 1];
  if (
    previous?.target.kind === "view" &&
    previous.target.viewId === "settings" &&
    previous.target.contentId === undefined &&
    !(
      previous.presentation &&
      typeof previous.presentation === "object" &&
      "detail" in previous.presentation &&
      previous.presentation.detail === true
    ) &&
    ticket.address
  ) {
    intent({ type: "history", ...ticket.address, delta: -1 });
    return;
  }
  return open({ kind: "view", viewId: "settings" }, ticket, null);
}
function showSyncSettings() {
  closeNavigation();
  void showSettings("sync");
}
async function showUpdates(): Promise<boolean> {
  const owner = ui.value;
  await owner?.session.load();
  if (!owner?.session.state.document || owner !== ui.value) return false;
  await showSettings("updates");
  return true;
}
watch(dictationSettingsRequested, () => void showSettings("dictation"));
function showPlugins(id?: string, ticket?: NavigationTicket) {
  return open({ kind: "view", viewId: "plugins", contentId: id }, ticket);
}
let workspaceGeneration = 0;
async function developPlugin(
  ticket: NavigationTicket,
  pluginId?: string,
  assignment?: string,
  sendAssignment = false,
) {
  const owner = ui.value;
  const chats = conversations.value;
  const generation = workspaceGeneration;
  if (!owner || !chats || !owner.session.current(ticket)) return;
  const id = await chats.createDevelopment(pluginId);
  const current = () => generation === workspaceGeneration;
  if (!id) {
    if (assignment && current()) throw new Error("chat.developmentUnavailable");
    return;
  }
  let opened = false;
  try {
    if (!current()) return;
    const chat = assignment ? workspaceChat(ticket.workspaceId, id) : undefined;
    if (chat && assignment) {
      chat.state.draft = assignment;
    }
    if (chat && sendAssignment) {
      // The chat view refreshes on mount and can supersede a pending status read.
      await chat.refresh();
      if (!current()) return;
      const status = chat.state.status;
      if (!status?.available || !status.selectedModel || status.modelError)
        throw new Error("native.ai.access.required");
      const settings = workspaceAiSettings(
        ticket.workspaceId,
        status.config?.connectionId,
      );
      if (
        !settings.state.settings ||
        settings.state.loading ||
        settings.state.error
      )
        await settings.refresh();
    }
    if (!current()) return;
    opened = await owner.coordinator.open(
      { kind: "new-conversation", conversationId: id },
      ticket,
      { isCurrent: current },
    );
    if (!current()) return;
    if (!opened && assignment) throw new Error("chat.developmentUnavailable");
    if (!opened) return;
    if (
      chat &&
      sendAssignment &&
      chat.state.draft === assignment &&
      !chat.state.running &&
      !chat.state.transcript.length
    ) {
      void chat.send().catch((error) => {
        chat.state.error = error;
      });
    }
    await focusView();
  } finally {
    if (!opened) discardUnsentChat(ticket.workspaceId, id);
  }
}
const investigationDrafts = new Map<string, string>();
const openingInvestigations = new Set<string>();
async function investigateAction(
  issue: ActionIssue,
  workKey: string,
  split: boolean,
  ticket: NavigationTicket,
  origin: string,
) {
  const owner = ui.value;
  const chats = conversations.value;
  const evidence = investigationContext(issue);
  const address = ticket.address;
  if (!owner || !chats || !evidence || !address) return;
  const current = () => {
    if (ui.value !== owner || !owner.session.current(ticket)) return false;
    const pane = owner.session.state.document?.layout.tabs
      .find((tab) => tab.id === address.tabId)
      ?.panes.find((pane) => pane.id === address.paneId);
    const target = pane && currentEntry(pane.navigation).target;
    return target?.kind === "conversation" && target.conversationId === origin;
  };
  const key = JSON.stringify([ticket.workspaceId, origin, workKey, issue.id]);
  if (!current() || openingInvestigations.has(key)) return;
  openingInvestigations.add(key);
  operationError.value = "";
  try {
    let id = investigationDrafts.get(key);
    if (!id) {
      id = await chats.createDevelopment(evidence.pluginId);
      if (!id) throw new Error("chat.developmentUnavailable");
      if (!current()) {
        discardUnsentChat(ticket.workspaceId, id);
        return;
      }
      const chat = workspaceChat(ticket.workspaceId, id);
      await chat.renameTitle(
        t("chat.recoveryInvestigationTitle", { plugin: evidence.pluginId }),
      );
      chat.state.draft = t("chat.recoveryInvestigation", {
        plugin: evidence.pluginId,
        action: evidence.action,
        evidence: {
          "chat.recoveryEvidenceUnconfirmed": t(
            "chat.recoveryEvidenceUnconfirmed",
          ),
          "chat.recoveryEvidenceAccessDenied": t(
            "chat.recoveryEvidenceAccessDenied",
          ),
          "chat.recoveryEvidenceUnknown": t("chat.recoveryEvidenceUnknown"),
        }[evidence.evidence],
      });
      investigationDrafts.set(key, id);
    }
    await workspaceChat(ticket.workspaceId, id).persistPreparedAssignment(
      current,
    );
    if (!current()) return;
    const target = { kind: "conversation", conversationId: id } as const;
    const alreadyOpen = owner.session.state.document?.layout.tabs.some((tab) =>
      tab.panes.some((pane) => {
        const visible = currentEntry(pane.navigation).target;
        return visible.kind === "conversation" && visible.conversationId === id;
      }),
    );
    if (wide.value && !props.mobile && split && !alreadyOpen) {
      const result = await owner.session.runIntent(
        { type: "split", ...address, edge: "right", target },
        "button",
        current,
      );
      if (result.status === "limit") {
        operationError.value = {
          key: "layoutUi.paneLimit",
          params: { count: MAX_PANES_PER_TAB },
        };
        return;
      }
      if (result.status === "applied") investigationFocus.value = id;
      return;
    }
    const opened = await open(target, ticket, undefined, current);
    if (opened && ui.value === owner) {
      if (!alreadyOpen)
        workspaceChat(ticket.workspaceId, origin).state.recoveryFocus =
          JSON.stringify([workKey, issue.id]);
      investigationFocus.value = id;
    }
  } catch (error) {
    if (current()) operationError.value = error;
  } finally {
    openingInvestigations.delete(key);
  }
}
const operationError = ref<unknown>("");
const layoutError = computed(
  () => operationError.value || ui.value?.session.state.error,
);
const errorDismissed = ref(false);
watch([ui, layoutError], () => {
  errorDismissed.value = false;
});
const navigationId = useId();
const drawerControl =
  useTemplateRef<InstanceType<typeof SituateDialog>>("drawerControl");
const drawer = computed(() => drawerControl.value?.element);
const shell = useTemplateRef<HTMLElement>("shell");
const archiveFeedback = ref("");
const archiveError = ref<{ id: string; archived: boolean }>();
const layout = useTemplateRef<InstanceType<typeof WorkspaceLayout>>("layout");
const drawerBar = computed(() => {
  const bar = layout.value?.headerInsets;
  // The drawer's first button starts 16px from the left edge.
  if (!bar || bar.left > 16) return undefined;
  return {
    "--drawer-bar-top": `${bar.top}px`,
    "--drawer-bar-height": "var(--workspace-bar-height)",
  };
});
const activeView = useTemplateRef<InstanceType<typeof ViewHost>>("activeView");
let viewFocusPending = false;
const reloadDialogControl = useTemplateRef<InstanceType<typeof SituateDialog>>(
  "reloadDialogControl",
);
const reloadDialog = computed(() => reloadDialogControl.value?.element);
watch(
  () => props.currentWorkspaceId,
  (scope) => {
    ++workspaceGeneration;
    setupRequest.value = undefined;
    if (scope && supportsFirstDay(scope, props.mobile))
      void ensureFirstDayLoaded(scope).catch(() => undefined);
    composerFocus.value = undefined;
    investigationFocus.value = undefined;
    operationError.value = "";
    archiveFeedback.value = "";
    archiveError.value = undefined;
    closeNavigation();
    void conversations.value?.refresh();
    void conversations.value?.refreshActivity();
    void ui.value?.session.load();
  },
  { immediate: true },
);
const prefetchCandidates = computed(() => {
  const state = conversations.value?.state;
  if (
    !state?.loaded ||
    !document.value ||
    (wide.value ? sidebarCollapsed.value : !navigationOpen.value)
  )
    return [];
  const active = state.conversations
    .filter((item) => !item.archived)
    .slice(0, 3);
  const archive =
    state.archive.open && state.archive.loaded
      ? state.conversations.filter((item) => item.archived).slice(0, 2)
      : [];
  return [...active, ...archive].map((item) => item.id);
});
watch(
  [
    () => props.currentWorkspaceId,
    () => JSON.stringify(prefetchCandidates.value),
  ],
  ([scope], _, cleanup) => {
    if (scope && prefetchCandidates.value.length)
      cleanup(scheduleConversationPrefetch(scope, prefetchCandidates.value));
  },
  { flush: "post", immediate: true },
);
function closeNavigation() {
  const opened = drawer.value?.open;
  drawer.value?.close();
  navigationOpen.value = false;
  if (opened) focusNavigation();
}
async function focusView() {
  await nextTick();
  viewFocusPending = !layout.value;
  layout.value?.focusPaneHeader();
}
async function open(
  target: ViewTarget,
  ticket?: NavigationTicket,
  presentation?: PresentationValue,
  allowed = () => true,
): Promise<boolean> {
  const owner = ui.value;
  if (!owner || !allowed()) return false;
  const generation = workspaceGeneration;
  const current = () => generation === workspaceGeneration && allowed();
  operationError.value = "";
  try {
    const opened = await owner.coordinator.open(
      target,
      ticket,
      { isCurrent: current },
      presentation,
    );
    if (!current()) return opened;
    closeNavigation();
    if (opened || presentation !== undefined) await focusView();
    return opened;
  } catch (error) {
    if (current()) operationError.value = error;
    return false;
  }
}
provide(
  guideNavigationKey,
  computed(() => (document.value ? (target) => open(target) : undefined)),
);

async function newConversation({
  address,
  reference,
  allowed = () => true,
  inNewTab = false,
}: {
  address?: PaneAddress;
  reference?: FilePaneReference;
  allowed?: () => boolean;
  inNewTab?: boolean;
} = {}): Promise<boolean> {
  const owner = ui.value,
    chats = conversations.value;
  const current = () => ui.value === owner && allowed();
  if (!owner || !chats || !current()) return false;
  const destination = owner.session.state.document
    ? owner.session.capture(address)
    : undefined;
  await owner.session.load();
  const ticket = destination ?? owner.session.capture(address);
  if (!current() || !owner.session.current(ticket)) return false;
  if (!inNewTab) closeNavigation();
  operationError.value = "";
  let draftId: string | undefined;
  let opened = false;
  try {
    const captured =
      reference?.kind === "live"
        ? await captureReference(
            owner.session.workspaceId,
            reference.path,
            reference.expectedRevision,
          )
        : reference;
    if (!current() || !owner.session.current(ticket)) return false;
    const id = await chats.create();
    draftId = id;
    if (!id || !current() || !owner.session.current(ticket)) return false;
    if (captured)
      await workspaceChat(owner.session.workspaceId, id).addReference(captured);
    if (!current() || !owner.session.current(ticket)) return false;
    const draft = { kind: "new-conversation", conversationId: id } as const;
    opened = inNewTab
      ? await openInNewTab(draft)
      : await owner.coordinator.open(draft, ticket, { isCurrent: current });
    const target = activeTarget.value;
    if (
      opened &&
      current() &&
      target?.kind === "new-conversation" &&
      target.conversationId === id
    )
      composerFocus.value = id;
  } catch (error) {
    if (current()) operationError.value = error;
  } finally {
    if (draftId && !opened)
      discardUnsentChat(owner.session.workspaceId, draftId);
  }
  return opened;
}
function reference(value: unknown, address: PaneAddress) {
  const item = value as FilePaneReference;
  if (
    !item ||
    item.workspaceId !== props.currentWorkspaceId ||
    !safeFileTarget(item.path) ||
    !["live", "historical"].includes(item.kind) ||
    (item.kind === "live" &&
      (typeof item.expectedRevision !== "string" || !item.expectedRevision)) ||
    (item.kind === "historical" && !item.revision)
  )
    return;
  void newConversation({ address, reference: item });
}
function identity(value: unknown) {
  const change = value as FilePaneIdentityChange;
  if (
    !change ||
    change.workspaceId !== props.currentWorkspaceId ||
    change.kind !== "rename" ||
    !safeFileTarget(change.from) ||
    !safeFileTarget(change.to)
  )
    return;
  const renamed = (path: string) =>
    path === change.from || path.startsWith(`${change.from}/`)
      ? change.to + path.slice(change.from.length)
      : path;
  ui.value?.session.mapTargets((target) =>
    target.kind === "view" &&
    target.viewId === "files" &&
    target.contentId &&
    !target.revision
      ? { ...target, contentId: renamed(target.contentId) }
      : target,
  );
}
function intent(
  value: LayoutIntent,
  diagnostic?: import("../diagnostics").Context,
) {
  ui.value?.coordinator.dispatch(value, diagnostic);
}
function runLayoutAction(
  action: LayoutAction,
  control: string,
  isCurrent: () => boolean = () => true,
): Promise<LayoutActionResult> {
  const owner = ui.value;
  const generation = workspaceGeneration;
  return owner
    ? owner.session.runAction(
        action,
        control,
        () =>
          generation === workspaceGeneration &&
          owner === ui.value &&
          isCurrent(),
      )
    : Promise.resolve({ status: "unavailable" });
}
function hasActivity(tabId: string) {
  const tab = document.value?.layout.tabs.find((tab) => tab.id === tabId);
  return (
    !!tab && tabHasActivity(tab, (id) => !!conversations.value?.running(id))
  );
}
function showWorkspaces() {
  closeNavigation();
  emit("workspaces");
}
function closeWorkspace() {
  closeNavigation();
  emit("closeWorkspace");
}
function openWorkspace(id: string) {
  closeNavigation();
  emit("openWorkspace", id);
}
async function openNavigation(event: MouseEvent) {
  viewFocusPending = false;
  if (wide.value) {
    sidebarCollapsed.value = false;
    await nextTick();
    shell.value
      ?.querySelector<HTMLButtonElement>(".collapse-navigation")
      ?.focus();
    return;
  }
  (event.currentTarget as HTMLElement | null)?.focus();
  drawer.value?.showModal();
  navigationOpen.value = true;
}
async function collapseNavigation() {
  sidebarCollapsed.value = true;
  await nextTick();
  shell.value?.querySelector<HTMLButtonElement>(".open-navigation")?.focus();
}
function updateLayout(event: MediaQueryListEvent) {
  const restoreFocus =
    navigationOpen.value ||
    !!shell.value
      ?.querySelector(".desktop-sidebar")
      ?.contains(window.document.activeElement);
  wide.value = event.matches;
  if (wide.value) closeNavigation();
  if (restoreFocus)
    void nextTick(() => {
      if (!wide.value)
        shell.value
          ?.querySelector<HTMLButtonElement>(".open-navigation")
          ?.focus();
      else void focusView();
    });
}
function back(): boolean {
  if (reloadDialog.value?.open) {
    reloadDialog.value.close();
    return true;
  }
  if (document.value && layoutError.value && !errorDismissed.value) {
    errorDismissed.value = true;
    return true;
  }
  if (navigationOpen.value) {
    closeNavigation();
    return true;
  }
  if (layout.value?.back()) return true;
  if (!document.value && layoutError.value) {
    showWorkspaces();
    return true;
  }
  return stepHistory(-1);
}
function stepHistory(delta: -1 | 1): boolean {
  const tab = activeTab.value;
  const pane = tab?.panes.find((item) => item.id === tab.activePaneId);
  if (!tab || !pane) return false;
  const { cursor, entries } = pane.navigation;
  if (!entries[cursor + delta]) return false;
  void layout.value?.runShortcut({
    type: "history",
    tabId: tab.id,
    paneId: pane.id,
    delta,
  });
  return true;
}
function hasOpenOverlay(): boolean {
  return !!window.document.querySelector(
    'dialog[open], [popover]:popover-open:not([role="tooltip"])',
  );
}
function mouseHistory(delta: -1 | 1) {
  if (layout.value && !hasOpenOverlay()) stepHistory(delta);
}
function handleMouseHistory(event: MouseEvent) {
  if (event.defaultPrevented || (event.button !== 3 && event.button !== 4))
    return;
  event.preventDefault();
  mouseHistory(event.button === 3 ? -1 : 1);
}
let navigationFocusPending = false;
function focusNavigation(): void {
  viewFocusPending = false;
  const target = shell.value?.querySelector<HTMLButtonElement>(
    ".desktop-sidebar .workspace-menu, .open-navigation",
  );
  navigationFocusPending = !target;
  target?.focus();
}
watch(layout, () => {
  if (
    navigationFocusPending ||
    shell.value
      ?.querySelector(".layout-recovery-header")
      ?.contains(window.document.activeElement)
  )
    void nextTick(focusNavigation);
  else if (viewFocusPending && layout.value) void focusView();
});
async function revealConversation(conversationId: string): Promise<void> {
  const owner = ui.value;
  if (!owner) throw new Error("plugins.workspaceUnavailable");
  await owner.coordinator.open(
    { kind: "conversation", conversationId },
    owner.session.capture(),
  );
  if (
    ui.value !== owner ||
    activeTarget.value?.kind !== "conversation" ||
    activeTarget.value.conversationId !== conversationId
  )
    throw new Error("plugins.workspaceUnavailable");
  await focusView();
}
function focusFirstSteps(): boolean {
  const paneId = activeTab.value?.activePaneId;
  const pane = [
    ...(shell.value?.querySelectorAll<HTMLElement>("[data-pane]") ?? []),
  ].find((element) => element.dataset.pane === paneId);
  const heading = pane?.querySelector<HTMLElement>(
    "[data-first-steps-heading]",
  );
  heading?.focus();
  return !!heading && window.document.activeElement === heading;
}
defineExpose({
  back,
  mouseHistory,
  focusNavigation,
  focusFirstSteps,
  showPlugins,
  showUpdates,
  revealConversation,
});
watch(
  [ui, layout, () => props.mobile],
  ([workspace, surface, mobile], _, cleanup) => {
    if (!workspace?.shortcuts.platform || !surface || mobile) return;
    workspace.shortcuts.start();
    const unbind = workspace.shortcuts.bindLayout(surface.runPluginAction);
    cleanup(() => {
      unbind();
      workspace.shortcuts.stop();
    });
  },
  { flush: "post" },
);
async function runBuiltinAction(
  action: ShortcutAction,
  source: ActionSource,
  isCurrent: () => boolean,
): Promise<boolean> {
  if (
    !isCurrent() ||
    (source === "plugin" && window.document.querySelector("dialog[open]"))
  )
    return false;
  if (action.type === "new-chat")
    return newConversation({ allowed: isCurrent });
  if (action.type === "start-dictation")
    return source === "keyboard"
      ? (activeView.value?.dictate() ?? false)
      : false;
  if (action.type === "open-view")
    return open(
      { kind: "view", viewId: action.viewId },
      undefined,
      undefined,
      isCurrent,
    );
  const surface = layout.value;
  if (action.type === "prompt-tab-name")
    return surface?.promptRename() ?? false;
  const result =
    source === "plugin"
      ? await surface?.runPluginAction(action, isCurrent)
      : await surface?.runShortcut(action, isCurrent);
  return result?.status === "applied";
}
watch(
  ui,
  (workspace, _, cleanup) => {
    if (workspace) cleanup(workspace.shortcuts.bindActions(runBuiltinAction));
  },
  { immediate: true },
);
function shortcut(id: BuiltinActionId) {
  return !props.mobile ? ui.value?.shortcuts.hint(id) : undefined;
}
function runClick(id: BuiltinActionId) {
  return ui.value?.shortcuts.run(id, "click");
}
function handleShortcut(event: KeyboardEvent) {
  const surface = layout.value;
  const workspace = ui.value;
  if (
    !workspace?.shortcuts.platform ||
    props.mobile ||
    !surface ||
    event.defaultPrevented ||
    navigationOpen.value
  )
    return;
  const keys = keyCombination(event);
  if (!keys) return;
  const id = workspace.shortcuts.actionForKey(keys);
  if (
    !id ||
    event.target instanceof HTMLSelectElement ||
    hasOpenOverlay() ||
    (id === "chat.start-dictation" && !activeView.value?.canDictate)
  )
    return;
  event.preventDefault();
  if (event.repeat) return;
  void workspace.shortcuts.run(id, "keyboard").catch((error: unknown) => {
    if (ui.value === workspace) operationError.value = error;
  });
}
onMounted(() => {
  media.addEventListener("change", updateLayout);
  window.addEventListener("keydown", handleShortcut);
  window.addEventListener("mouseup", handleMouseHistory);
});
onBeforeUnmount(() => {
  ++workspaceGeneration;
  media.removeEventListener("change", updateLayout);
  window.removeEventListener("keydown", handleShortcut);
  window.removeEventListener("mouseup", handleMouseHistory);
  closeNavigation();
});
async function changeArchive(id: string, archived: boolean) {
  const generation = workspaceGeneration;
  archiveFeedback.value = "";
  try {
    if (
      (await conversations.value?.setArchived(id, archived)) &&
      generation === workspaceGeneration
    ) {
      archiveFeedback.value = t(
        archived ? "chat.conversationArchived" : "chat.conversationRestored",
      );
    }
  } catch {
    if (generation === workspaceGeneration)
      archiveError.value = { id, archived };
  }
}
async function dismissArchiveError() {
  const id = archiveError.value?.id;
  archiveError.value = undefined;
  await nextTick();
  const sidebar =
    shell.value?.querySelector(".desktop-sidebar") ??
    (drawer.value?.open ? drawer.value : undefined);
  const row = Array.from(
    sidebar?.querySelectorAll<HTMLElement>("[data-conversation-id]") ?? [],
  ).find(
    (item) =>
      item.dataset.conversationId === id &&
      item.closest("details")?.open !== false,
  );
  const target =
    row?.querySelector<HTMLElement>(".conversation-actions") ??
    sidebar?.querySelector<HTMLElement>(".conversation-archive summary");
  if (target) target.focus();
  else focusNavigation();
}
function retryArchive() {
  const failure = archiveError.value;
  void dismissArchiveError();
  if (failure) void changeArchive(failure.id, failure.archived);
}
const sidebar = computed(() => ({
  brandAssets: activeTheme.value?.brandAssets,
  workspaceName: props.workspaceName,
  openWorkspaces: props.openWorkspaces,
  currentWorkspaceId: props.currentWorkspaceId,
  mobile: props.mobile,
  conversations: conversations.value?.visibleConversations,
  archiveRetries: conversations.value?.archiveRetries,
  archiveFeedback: archiveFeedback.value,
  selectedConversation:
    activeTarget.value?.kind === "conversation"
      ? activeTarget.value.conversationId
      : undefined,
  conversationsLoading: !!conversations.value?.state.loading,
  conversationsLoaded: !!conversations.value?.state.loaded,
  conversationsHaveMore: conversations.value?.state.hasMore,
  archive: conversations.value?.state.archive,
  conversationCreating: !!conversations.value?.state.creating,
  conversationRunning: conversations.value?.running,
  conversationUnread: conversations.value?.unread,
  filesActive:
    activeTarget.value?.kind === "view" &&
    activeTarget.value.viewId === "files",
  settingsActive:
    activeTarget.value?.kind === "view" &&
    activeTarget.value.viewId === "settings",
  pluginsActive:
    activeTarget.value?.kind === "view" &&
    activeTarget.value.viewId === "plugins",
  availableViews: viewChoices.value,
  shortcut,
  pluginsAvailable: !!ui.value,
  pinnedViews: document.value?.pinnedViews ?? [],
  activeView:
    activeTarget.value?.kind === "view" ? activeTarget.value.viewId : undefined,
}));
async function openInNewTab(
  target: ViewTarget,
  presentation?: PresentationValue,
  isCurrent?: () => boolean,
): Promise<boolean> {
  const surface = layout.value;
  const result = await surface?.openInNewTab(target, presentation, isCurrent);
  if (result?.status !== "applied") return false;
  if (surface === layout.value && navigationOpen.value) {
    closeNavigation();
    await focusView();
  }
  return true;
}
const methodTour = shallowRef<{
  ticket: NavigationTicket;
  sourceEntryId: string;
}>();
const methodPhase = ref<MethodPhase | "captureTask">("intro");
const methodBusy = ref(false);
const workingGuide = computed(() => {
  const pane = methodTour.value?.ticket.address;
  if (!pane) return undefined;
  if (methodPhase.value === "captureTask")
    return {
      id: "captureTask",
      anchors: [
        {
          selector: `[data-pane="${CSS.escape(pane.paneId)}"] .chat-composer textarea`,
        },
      ],
      title: t("firstSteps.captureTask.label"),
      text: t("firstSteps.captureTask.hint"),
      action: t("firstSteps.captureTask.try"),
    };
  return methodGuideStep(methodPhase.value, pane.paneId);
});
type MethodTour = NonNullable<typeof methodTour.value>;
function currentMethodTour(tour: MethodTour): boolean {
  const address = tour.ticket.address;
  return (
    methodTour.value === tour &&
    !!ui.value?.session.current(tour.ticket) &&
    activeTab.value?.id === address?.tabId &&
    activeTab.value?.activePaneId === address?.paneId
  );
}
function onWorkspaceContext(): boolean {
  const target = activeTarget.value;
  return (
    target?.kind === "view" &&
    target.viewId === "settings" &&
    target.contentId === "context"
  );
}
function closeWorkingMethod(restoreFocus = true) {
  const phase = methodPhase.value;
  methodTour.value = undefined;
  methodBusy.value = false;
  if (!restoreFocus) return;
  void nextTick(() => {
    const selector =
      phase === "captureTask"
        ? '[data-first-step="captureTask"]'
        : phase === "intro"
          ? '[data-first-step="workingMethod"]'
          : "[data-working-method-document] h3";
    const pane = activeTab.value?.activePaneId;
    shell.value
      ?.querySelector(`[data-pane="${CSS.escape(pane ?? "")}"]`)
      ?.querySelector<HTMLElement>(selector)
      ?.focus();
  });
}
watch([ui, activeEntry, activeTab, layoutError, methodBusy], () => {
  const tour = methodTour.value;
  if (!tour) return;
  if (!currentMethodTour(tour) || layoutError.value) {
    closeWorkingMethod(false);
    return;
  }
  if (methodBusy.value) return;
  const kept =
    methodPhase.value === "document"
      ? onWorkspaceContext()
      : activeEntry.value?.id === tour.sourceEntryId;
  if (!kept) closeWorkingMethod(false);
});
async function advanceWorkingMethod() {
  const tour = methodTour.value;
  if (!tour || !currentMethodTour(tour) || methodBusy.value) return;
  if (methodPhase.value === "captureTask") {
    const target = activeTarget.value;
    closeWorkingMethod(false);
    if (target?.kind === "conversation" || target?.kind === "new-conversation")
      composerFocus.value = target.conversationId;
    return;
  }
  methodBusy.value = true;
  try {
    if (methodPhase.value === "intro") {
      const current = () => currentMethodTour(tour);
      const opened = await open(
        workspaceContextTarget,
        tour.ticket,
        { workspaceDocument: "method" },
        current,
      );
      if (!current()) return;
      if (!opened || !onWorkspaceContext()) {
        closeWorkingMethod(false);
        return;
      }
      methodPhase.value = "document";
      return;
    }
    const current = () => currentMethodTour(tour) && onWorkspaceContext();
    const file = await readWorkspaceDocument(
      workspaceSession(tour.ticket.workspaceId),
      workingMethodPath,
    );
    if (!current()) return;
    const revision = file?.version.text.trim()
      ? file.version.revision
      : undefined;
    await openFirstStepDraft(
      tour.ticket.workspaceId,
      "workingMethod",
      current,
      revision,
    );
    if (methodTour.value === tour) closeWorkingMethod(false);
  } catch (error) {
    if (currentMethodTour(tour)) {
      closeWorkingMethod(false);
      operationError.value = error;
    }
  } finally {
    if (methodTour.value === tour) methodBusy.value = false;
  }
}

provide(startFirstStepKey, async (scope, sourceId, suggestion) => {
  const owner = ui.value;
  const source = activeEntry.value;
  const target = source?.target;
  const layoutDocument = document.value;
  if (
    !owner ||
    !source ||
    !layoutDocument ||
    owner.session.workspaceId !== scope ||
    (target?.kind !== "conversation" && target?.kind !== "new-conversation") ||
    target.conversationId !== sourceId
  )
    return;
  const ticket = owner.session.capture();
  const generation = workspaceGeneration;
  const current = () =>
    generation === workspaceGeneration &&
    owner.session.current(ticket) &&
    activeEntry.value?.id === source.id;
  if (!current()) return;
  if (suggestion === "workingMethod" || suggestion === "captureTask") {
    methodPhase.value =
      suggestion === "workingMethod" ? "intro" : "captureTask";
    methodBusy.value = false;
    methodTour.value = { ticket, sourceEntryId: source.id };
    return;
  }
  await openFirstStepDraft(scope, suggestion, current);
});
function assertDraftTabAvailable() {
  if ((document.value?.layout.tabs.length ?? 0) >= MAX_OPEN_TABS)
    throw { key: "layoutUi.tabLimit", params: { count: MAX_OPEN_TABS } };
}
async function openRetainedDraft(
  id: string | undefined,
  generation: number,
  current: () => boolean,
  presentation?: PresentationValue,
) {
  if (!id || generation !== workspaceGeneration) return;
  void conversations.value?.refresh();
  if (!current()) return;
  const result = await layout.value?.openInNewTab(
    { kind: "conversation", conversationId: id },
    presentation,
    current,
  );
  if ((!result || result.status === "unavailable") && current())
    throw new Error("firstSteps.startFailed");
  const openedTarget = activeTarget.value;
  if (
    result?.status === "applied" &&
    generation === workspaceGeneration &&
    openedTarget?.kind === "conversation" &&
    openedTarget.conversationId === id
  )
    composerFocus.value = id;
}
async function openFirstStepDraft(
  scope: string,
  suggestion: FirstStep,
  current: () => boolean,
  revision?: string,
) {
  assertDraftTabAvailable();
  const generation = workspaceGeneration;
  let id: string | undefined;
  try {
    id = await startFirstStep(scope, suggestion, !!revision, revision);
  } catch {
    throw new Error("firstSteps.startFailed");
  }
  await openRetainedDraft(id, generation, current);
}

async function startWorkspaceContextChat(
  ticket: NavigationTicket,
  request: WorkspaceContextChat,
) {
  const generation = workspaceGeneration;
  const entry = activeEntry.value?.id;
  const current = () =>
    generation === workspaceGeneration &&
    !!ui.value?.session.current(ticket) &&
    activeEntry.value?.id === entry &&
    onWorkspaceContext();
  if (!current()) return;
  assertDraftTabAvailable();
  const id = await createWorkspaceContextChat(ticket.workspaceId, request);
  await openRetainedDraft(id, generation, current, {
    suppressFirstSteps: true,
  });
}
type ChatList = NonNullable<typeof conversations.value>;
const listFailure = shallowRef<{
  chats: ChatList;
  error: unknown;
  retry: () => void;
}>();
const currentListFailure = computed(() =>
  listFailure.value?.chats === conversations.value
    ? listFailure.value
    : undefined,
);
watch(conversations, () => {
  listFailure.value = undefined;
});
async function runConversationListAction(
  action: (chats: ChatList) => Promise<void>,
) {
  const chats = conversations.value;
  if (!chats) return;
  listFailure.value = undefined;
  try {
    await action(chats);
  } catch (error) {
    if (chats === conversations.value)
      listFailure.value = {
        chats,
        error,
        retry: () => void runConversationListAction(action),
      };
  }
}
const sidebarActions = {
  archive: changeArchive,
  archiveOpen: (open: boolean) =>
    runConversationListAction((chats) => chats.setArchiveOpen(open)),
  moreConversations: (archived: boolean, afterLoad?: () => Promise<void>) =>
    runConversationListAction(async (chats) => {
      await chats.loadMore(archived);
      await afterLoad?.();
    }),
  conversation: (id: string) =>
    open({ kind: "conversation", conversationId: id }),
  conversationInNewTab: (id: string) =>
    openInNewTab({ kind: "conversation", conversationId: id }),
  viewInNewTab: (id: string) => openInNewTab({ kind: "view", viewId: id }),
  newConversation: () => runClick("chat.new"),
  newConversationInNewTab: () => newConversation({ inNewTab: true }),
  files: () => runClick("navigation.files"),
  view: (id: string) => {
    const action = viewActionId(id);
    return action ? runClick(action) : open({ kind: "view", viewId: id });
  },
  pin: (id: string) => ui.value?.session.pin(id),
  workspaces: showWorkspaces,
  closeWorkspace,
  openWorkspace,
  connect: () => runClick("navigation.settings"),
  plugins: () => runClick("navigation.plugins"),
  collapse: collapseNavigation,
  close: closeNavigation,
};
</script>

<template>
  <div
    ref="shell"
    class="app-shell"
    :class="{ 'sidebar-collapsed': wide && sidebarCollapsed }"
    :data-theme-surface="activeTheme ? '' : undefined"
    :data-brand-assets="activeTheme?.brandAssets"
    :style="activeTheme?.variables"
  >
    <aside
      v-if="wide && !sidebarCollapsed"
      :id="sidebarId"
      class="desktop-sidebar"
      :style="{ flexBasis: `${sidebarWidth}px` }"
    >
      <AppSidebar v-bind="sidebar" v-on="sidebarActions">
        <template v-if="sync" #sync-status
          ><SyncIndicator :sync="sync" @settings="showSyncSettings"
        /></template>
      </AppSidebar>
      <SituateResizeHandle
        v-model="sidebarWidth"
        :min="224"
        :max="480"
        :reset-value="300"
        :label="t('navigation.resizeSidebar')"
        :controls="sidebarId"
      />
    </aside>
    <section
      v-if="ui"
      class="workspace-content"
      :class="{ 'mobile-workspace': mobile }"
    >
      <slot name="setup" />
      <header
        v-if="!layout && (!wide || sidebarCollapsed)"
        class="layout-recovery-header"
      >
        <SituateIconButton
          class="open-navigation"
          icon="menu"
          :label="t('navigation.openNavigation')"
          :aria-controls="navigationId"
          :aria-expanded="navigationOpen"
          @click="openNavigation"
        />
      </header>
      <SituateErrorScreen
        v-if="layoutError && !document"
        :title="t('layoutHost.openFailedTitle')"
        :message="localizeError(layoutError)"
      >
        <template #actions>
          <SituateButton
            :busy="ui.session.state.loading"
            @click="ui.session.retry()"
          >
            {{ t("layoutHost.retry") }}
          </SituateButton>
          <SituateButton variant="secondary" @click="showWorkspaces">
            {{ t("errorRecovery.workspaces") }}
          </SituateButton>
          <ErrorActions
            boundary="workspace"
            :error="layoutError"
            :scope="ui.session.workspaceId"
          />
        </template>
      </SituateErrorScreen>
      <WorkspaceLoading
        v-if="!layout && (!layoutError || document)"
        :pending="ui.session.state.loading || !!document"
      />
      <div v-if="layoutError && document" class="layout-notice">
        <SituateButton variant="secondary" @click="errorDismissed = false">
          {{ t("errorRecovery.review") }}
        </SituateButton>
      </div>
      <ErrorDialog
        :open="!!layoutError && !!document && !errorDismissed"
        :message="localizeError(layoutError)"
        @dismiss="errorDismissed = true"
      >
        <template #actions>
          <SituateButton
            @click="
              operationError = '';
              ui.session.retry();
            "
          >
            {{ t("layoutHost.retry") }}
          </SituateButton>
          <SituateButton
            variant="ghost"
            v-if="document"
            @click="reloadDialog?.showModal()"
          >
            {{ t("layoutHost.reload") }}
          </SituateButton>
          <ErrorActions
            boundary="workspace"
            :error="layoutError"
            :scope="ui.session.workspaceId"
          />
        </template>
      </ErrorDialog>
      <WorkspaceLayout
        v-if="document"
        ref="layout"
        :state="document.layout"
        :workspace-id="ui.session.workspaceId"
        :mobile="mobile"
        :title-for="ui.titleFor"
        :run-action="runLayoutAction"
        :shortcut="shortcut"
        :has-activity="hasActivity"
        :conversation-unread="conversations?.unread"
        :has-unread="conversations?.hasUnread"
        :show-navigation="!wide || sidebarCollapsed"
        :navigation-id="navigationId"
        :navigation-open="navigationOpen"
        @intent="intent"
        @navigation="openNavigation"
      >
        <template #pane="{ pane, tab, active }"
          ><ViewHost
            :ui="ui"
            :pane="pane"
            :tab="tab"
            :workspace-name="workspaceName ?? ''"
            :workspace-root="mobile ? undefined : workspacePath"
            :ref="active ? 'activeView' : undefined"
            :focus-conversation="
              active ? (investigationFocus ?? composerFocus) : undefined
            "
            :dictation-shortcut="
              active ? shortcut('chat.start-dictation') : undefined
            "
            @composer-focused="clearComposerFocus"
            @new-conversation="
              newConversation({ address: { tabId: tab.id, paneId: pane.id } })
            "
            @reference="reference($event, { tabId: tab.id, paneId: pane.id })"
            @open-in-new-tab="openInNewTab"
            @investigate="investigateAction"
            @identity="identity"
            @error="operationError = $event"
          >
            <template #settings="{ component, entry, ticket, retain }">
              <component
                :is="component"
                :mobile="mobile"
                :workspace-scope="currentWorkspaceId"
                :on-workspace-context-chat="
                  (request: WorkspaceContextChat) =>
                    startWorkspaceContextChat(ticket, request)
                "
                :shortcuts="ui.shortcuts"
                :workspace-name="workspaceName"
                :workspace-display="
                  workspacePath && localizeProvidedText(workspacePath)
                "
                :appearance="appearance"
                :accent="accent"
                :appearance-loading="appearanceLoading"
                :appearance-saving="appearanceSaving"
                :appearance-error="appearanceError"
                :themes="themeOptions"
                :selected-theme="selectedTheme"
                :snapshot="localization ?? null"
                :loading="localizationLoading ?? false"
                :saving="localizationSaving ?? false"
                :error="localizationError ?? ''"
                :content-id="
                  entry.target.kind === 'view'
                    ? entry.target.contentId
                    : undefined
                "
                :presentation="entry.presentation"
                :incident-history="incidentHistory"
                :incident-request="
                  active && incidentRequest?.entryId === entry.id
                    ? incidentRequest?.incident
                    : undefined
                "
                @incident-reviewed="incidentRequest = undefined"
                :sync="sync"
                @sync-status="updateSyncStatus"
                @presentation="retain"
                @accent="emit('accent', $event)"
                @theme="emit('theme', $event)"
                @retry-appearance="emit('retryAppearance')"
                @navigate="open($event, ticket)"
                @overview="showSettingsOverview(pane, ticket)"
                @connect="emit('connect')"
                @change="emit('preferences', $event)"
                @retry="emit('retryLocalization')"
              />
            </template>
            <template #documents="{ component, entry, ticket, retain }">
              <component
                :is="component"
                :plugins="ui.plugins"
                :presentation="entry.presentation"
                @presentation="retain"
                @sources="
                  (id?: string) =>
                    open(
                      { kind: 'view', viewId: 'plugins', contentId: id },
                      ticket,
                      id ? undefined : { section: 'sources' },
                    )
                "
                @develop="developPlugin(ticket)"
                @error="operationError = $event"
              />
            </template>
            <template #plugins="{ component, entry, ticket }">
              <component
                :is="component"
                :ui="ui"
                :scope="ui.session.workspaceId"
                :focus-sources="
                  !!entry.presentation &&
                  typeof entry.presentation === 'object' &&
                  'section' in entry.presentation &&
                  entry.presentation.section === 'sources'
                "
                :selected-plugin="
                  entry.target.kind === 'view'
                    ? entry.target.contentId
                    : undefined
                "
                :ticket="ticket"
                :on-develop="
                  (id?: string, draft?: string) =>
                    developPlugin(ticket, id, draft)
                "
                :on-setup="
                  conversations
                    ? (id?: string) =>
                        (setupRequest = { scope: ticket.workspaceId, id })
                    : undefined
                "
                @opened="focusView"
              />
            </template>
          </ViewHost>
        </template>
      </WorkspaceLayout>
      <MailMigration
        v-if="document && conversations"
        :key="`mail-${ui.session.workspaceId}`"
        :scope="ui.session.workspaceId"
        :develop="
          (assignment) =>
            developPlugin(ui!.session.capture(), undefined, assignment)
        "
        @error="operationError = $event"
      />
      <PluginDeviceSetup
        v-if="document && conversations && ui.plugins"
        :key="ui.session.workspaceId"
        :plugins="ui.plugins"
        :linked="sync?.status === 'linked' || sync?.status === 'published'"
        :request="
          setupRequest?.scope === ui.session.workspaceId
            ? setupRequest
            : undefined
        "
        :develop="
          (assignment) =>
            developPlugin(ui!.session.capture(), undefined, assignment, true)
        "
        @close="setupRequest = undefined"
        @error="operationError = $event"
      />
      <span class="sr-only" role="status">{{
        visibleIncident ? t("diagnostics.newIncident") : ""
      }}</span>
      <div v-if="visibleIncident" class="incident-indicator">
        <SituateButton
          variant="ghost"
          size="small"
          :aria-label="t('diagnostics.viewIncident')"
          @click="reviewIncident"
        >
          <SituateIcon name="info" />{{ t("diagnostics.newIncident") }}
        </SituateButton>
      </div>
      <ErrorDialog
        :open="!!placementError && !!document"
        :message="placementError"
        @dismiss="ui.coordinator.dismissPlacementError()"
      />
      <ErrorDialog
        v-if="currentListFailure"
        open
        :message="localizeError(currentListFailure.error)"
        @dismiss="listFailure = undefined"
      >
        <template #actions>
          <SituateButton @click="currentListFailure.retry()">{{
            t("layoutHost.retry")
          }}</SituateButton>
        </template>
      </ErrorDialog>
      <SituateDialog
        ref="reloadDialogControl"
        class="layout-confirmation"
        :aria-label="t('layoutHost.reloadTitle')"
        @cancel.prevent="reloadDialog?.close()"
      >
        <h2>{{ t("layoutHost.reloadTitle") }}</h2>
        <p>{{ t("layoutHost.reloadHelp") }}</p>
        <SituateDialogActions
          ><SituateButton
            variant="secondary"
            type="button"
            autofocus
            @click="reloadDialog?.close()"
          >
            {{ t("layoutHost.cancel") }}
          </SituateButton>
          <SituateButton
            variant="primary"
            type="button"
            @click="
              reloadDialog?.close();
              ui.session.reload();
            "
          >
            {{ t("layoutHost.reload") }}
          </SituateButton>
        </SituateDialogActions>
      </SituateDialog>
    </section>
    <SituateDialog
      appearance="plain"
      :id="navigationId"
      ref="drawerControl"
      class="navigation-drawer"
      :style="drawerBar"
      :aria-label="t('navigation.workspaceNavigation')"
      @cancel.self.prevent="closeNavigation"
      @close="navigationOpen = drawer?.open ?? false"
      @click="$event.target === drawer && closeNavigation()"
    >
      <AppSidebar v-if="!wide" v-bind="sidebar" drawer v-on="sidebarActions">
        <template v-if="sync" #sync-status
          ><SyncIndicator :sync="sync" @settings="showSyncSettings"
        /></template>
      </AppSidebar>
    </SituateDialog>
    <GuideOverlay
      v-if="workingGuide && shell"
      :scope="shell"
      :step="workingGuide"
      :close-label="t('firstSteps.method.close')"
      :busy="methodBusy"
      @close="closeWorkingMethod()"
      @advance="advanceWorkingMethod"
    />
    <ErrorDialog
      :open="!!archiveError"
      :message="t('chat.archiveChangeFailed')"
      @dismiss="dismissArchiveError"
    >
      <template #actions>
        <SituateButton variant="primary" @click="retryArchive">
          {{ t("navigation.retry") }}
        </SituateButton>
      </template>
    </ErrorDialog>
  </div>
</template>

<style scoped>
.app-shell {
  --workspace-bar-height: 56px;
  display: flex;
  height: 100%;
  padding-left: env(safe-area-inset-left, 0px);
  padding-right: env(safe-area-inset-right, 0px);
  min-height: 0;
  min-width: 0;
  flex: 1;
}
.app-shell[data-brand-assets="on-dark"] {
  --chat-bend-depth: var(--situate-violet);
  --chat-mini-bend-ink: var(--situate-bend-highlight);
  --chat-mini-bend-paused-surface: color-mix(
    in srgb,
    var(--chat-mini-bend-ink) 12%,
    var(--situate-surface)
  );
}
.desktop-sidebar {
  position: relative;
  flex: 0 0 300px;
  min-width: 0;
  min-height: 0;
  border-right: 1px solid var(--situate-line);
}
.workspace-content {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  flex: 1;
  --workspace-bottom-inset: var(
    --app-safe-area-bottom,
    env(safe-area-inset-bottom, 0px)
  );
}
.mobile-workspace {
  /* The workspace already reserves the gesture area outside the chat. */
  --chat-bottom-gap: max(
    0px,
    calc(var(--situate-space-3) - var(--workspace-bottom-inset))
  );
}
[data-viewport-occluded] .mobile-workspace {
  --chat-bottom-gap: var(--situate-space-2);
}
.workspace-content::after {
  content: "";
  flex: 0 0
    calc(var(--workspace-bottom-inset) - var(--workspace-edge-bottom, 0px));
  background: var(--situate-surface);
}
/* A full-bleed view with its own surfaces keeps the clearance inside them. */
.workspace-content:not(:has(> .incident-indicator)):has(
    > :deep(
      :is(.narrow-tabs, .lone-pane)
        .pane-tile.compact.active
        .workspace-safe-area-surface
    )
  ) {
  --workspace-edge-bottom: var(--workspace-bottom-inset);
}
.workspace-content > :deep(.topic-window) {
  flex: 1;
  min-height: 0;
}
.incident-indicator {
  display: flex;
  justify-content: flex-end;
  flex: none;
  padding-inline: var(--situate-space-3);
  border-top: 1px solid var(--situate-line);
  background: var(--situate-surface);
}
:global(body:has(.update-notice) .incident-indicator) {
  padding-inline-end: calc(var(--situate-space-3) + 60px);
}
.incident-indicator button {
  display: inline-flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-height: 44px;
}
.incident-indicator svg {
  width: 16px;
  height: 16px;
}
.layout-recovery-header {
  flex-shrink: 0;
  padding: max(12px, var(--app-safe-area-top, 0px)) 24px 12px;
  background: var(--situate-surface);
  border-bottom: 1px solid var(--situate-line);
}
.layout-notice {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
  padding: var(--situate-space-2) var(--situate-space-4);
  flex-wrap: wrap;
}
.navigation-drawer {
  margin: 0;
  width: min(320px, calc(100vw - 32px));
  height: var(--app-viewport-height, 100dvh);
  max-height: none;
  max-width: none;
  padding: 0 0 0 env(safe-area-inset-left, 0px);
  border: 0;
  border-right: 1px solid var(--situate-line);
  background: var(--app-sidebar-surface, var(--app-navigation-surface));
}
.navigation-drawer::backdrop {
  background: rgb(32 20 42 / 30%);
}
</style>
