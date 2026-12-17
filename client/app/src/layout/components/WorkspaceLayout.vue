<script setup lang="ts">
import {
  useTemplateRef,
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  shallowRef,
  watch,
  useId,
} from "vue";
import {
  SituateDialog,
  SituateButton,
  SituateDialogActions,
  SituateInput,
  SituateIcon,
  SituateIconButton,
  SituateMenu,
  SituateSelect,
  type ShortcutHint,
} from "@situate/ui";
import { diagnosticsFor, type Context } from "../../diagnostics";
import { layoutAction } from "../../diagnostics/actions";
import WorkingIndicator from "../../components/WorkingIndicator.vue";
import UnreadDot from "../../components/UnreadDot.vue";
import ErrorDialog from "../../errors/ErrorDialog.vue";
import MaximizedPaneHeader from "./MaximizedPaneHeader.vue";
import { t } from "@situate/localization";
import { displayDivision, mobilePresentation, tabBarInsets } from "./geometry";
import PaneLayout from "./PaneLayout.vue";
import PaneControls from "./PaneControls.vue";
import PaneHistory from "./PaneHistory.vue";
import PanePager from "./PanePager.vue";
import TabActions from "./TabActions.vue";
import {
  selectedTab as activeTab,
  layoutLimit,
  tabTitle,
  type LayoutState,
  type LayoutIntent,
  type Pane,
} from "../model";
import {
  currentEntry,
  type PresentationValue,
  type ViewTarget,
} from "../navigation";
import { MAX_OPEN_TABS, MAX_PANES_PER_TAB } from "../limits";
import { paneOrder, type PaneEdge } from "../tree";
import { edges, edgeTitle } from "./edges";
import type { LayoutAction, LayoutActionResult } from "../actions";
import type { BuiltinActionId } from "../shortcuts";
const props = defineProps<{
  state: LayoutState;
  workspaceId?: string;
  mobile?: boolean;
  titleFor: (target: ViewTarget) => string;
  runAction: (
    action: LayoutAction,
    control: string,
    isCurrent?: () => boolean,
  ) => Promise<LayoutActionResult>;
  hasActivity?: (tabId: string) => boolean;
  conversationUnread?: (id: string) => boolean;
  hasUnread?: boolean;
  shortcut?: (id: BuiltinActionId) => ShortcutHint | undefined;
  showNavigation?: boolean;
  navigationId?: string;
  navigationOpen?: boolean;
}>();
defineSlots<{
  pane(props: {
    pane: Pane;
    tab: LayoutState["tabs"][number];
    active: boolean;
  }): unknown;
}>();
const paneTitle = (pane: Pane) =>
  props.titleFor(currentEntry(pane.navigation).target);
const tabName = (tab: LayoutState["tabs"][number]) =>
  tabTitle(tab, props.titleFor);
const paneById = (id: string) =>
  tab.value!.panes.find((pane) => pane.id === id)!;
const emit = defineEmits<{
  intent: [intent: LayoutIntent, diagnostic?: Context];
  navigation: [event: MouseEvent];
}>();
const tab = computed(() => activeTab(props.state));
const visitedTabs = shallowRef(new Set<string>());
watch(
  [() => props.state.tabs, () => tab.value?.id],
  ([tabs, activeId]) => {
    visitedTabs.value = new Set(
      tabs
        .map((item) => item.id)
        .filter((id) => id === activeId || visitedTabs.value.has(id)),
    );
  },
  { immediate: true },
);
const limitError = ref<ReturnType<typeof layoutLimit>>();
let limitPaneAnchor: HTMLElement | undefined;
const limitMessage = computed(() =>
  limitError.value === "tabs"
    ? t("layoutUi.tabLimit", { count: MAX_OPEN_TABS })
    : limitError.value === "panes"
      ? t("layoutUi.paneLimit", { count: MAX_PANES_PER_TAB })
      : "",
);
const surfaceMenu = ref<InstanceType<typeof TabActions>>();
const maximizedHeaders = ref<InstanceType<typeof MaximizedPaneHeader>[]>([]);
const overviewMenus = ref<InstanceType<typeof TabActions>[]>([]);
const instanceId = useId();
const root = ref<HTMLElement>();
const tablist = ref<HTMLElement>();
const tabNavigation = ref<HTMLElement>();
const overflowing = ref(false);
const dialogControl =
  useTemplateRef<InstanceType<typeof SituateDialog>>("dialogControl");
const dialog = computed(() => dialogControl.value?.element);
const area = ref({ x: 0, y: 0, width: 1200, height: 0 });
const division = ref<string>();
const foldingDisplay = ref(false);
const bar = ref<string>();
const display = computed(() => displayDivision(division.value));
const headerInsets = computed(() =>
  props.mobile ? tabBarInsets(area.value, display.value, bar.value) : undefined,
);
const presentation = computed(() =>
  props.mobile
    ? mobilePresentation(tab.value?.layout, area.value, display.value)
    : { narrow: area.value.width < 660 },
);
const narrow = computed(() => presentation.value.narrow);
const windowStyle = computed(() => {
  const { left, right, bookEdge } = presentation.value;
  const reserved = headerInsets.value;
  return {
    "--bar-left": reserved ? `${reserved.left}px` : undefined,
    "--bar-right": reserved ? `${reserved.right}px` : undefined,
    "--bar-top": reserved ? `${reserved.top}px` : undefined,
    "--division-left": left ? `${left}px` : undefined,
    "--division-right": right ? `${right}px` : undefined,
    "--book-edge": bookEdge
      ? `${bookEdge - (reserved?.left ?? 0)}px`
      : undefined,
  };
});
const multipleTabs = computed(() => props.state.tabs.length > 1);
const paneIds = computed(() => (tab.value ? paneOrder(tab.value.layout) : []));
function paneUnread(pane: Pane) {
  const target = currentEntry(pane.navigation).target;
  return (
    target.kind === "conversation" &&
    !!props.conversationUnread?.(target.conversationId)
  );
}
const unreadTabs = computed(
  () =>
    new Set(
      props.state.tabs
        .filter((item) => item.panes.some(paneUnread))
        .map((item) => item.id),
    ),
);
const pagerPanes = computed(() => {
  const current = tab.value;
  return current
    ? paneIds.value.map((id) => {
        const pane = current.panes.find((pane) => pane.id === id)!;
        return { id, title: paneTitle(pane), unread: paneUnread(pane) };
      })
    : [];
});
function displayedPaneId(item: LayoutState["tabs"][number]) {
  return narrow.value
    ? item.activePaneId
    : item.maximizedPaneId || item.activePaneId;
}
function showsSinglePane(item: LayoutState["tabs"][number]) {
  return item.panes.length === 1 || narrow.value || !!item.maximizedPaneId;
}
const focusPane = computed(() => {
  const current = tab.value;
  return current?.panes.find((pane) => pane.id === displayedPaneId(current));
});
const lonePane = computed(() => paneIds.value.length === 1);
const single = computed(() => !!tab.value && showsSinglePane(tab.value));
const dragging = ref<string | null>(null);
const draggedTabId = ref<string>();
const tabDrop = ref<{ tabId: string; position: "before" | "after" }>();
watch(narrow, clearTabDrag);
const paneMenuId = `${instanceId}-pane-options`;
const paneMenu = ref<{
  paneId: string;
  anchor: HTMLElement;
  initialFocus: "first" | "last";
}>();
const mode = ref<"tab" | "move" | "all">("tab");
const selectedPane = ref("");
const selectedTab = ref("");
const renameOrigin = ref<"surface" | "all">("surface");
const overviewFocus = ref("");
const editedTab = computed(() =>
  props.state.tabs.find((item) => item.id === selectedTab.value),
);
const tabCount = computed(() =>
  props.state.tabs.length === 1
    ? t("layoutUi.oneTab")
    : t("layoutUi.tabCount", { count: props.state.tabs.length }),
);
const name = ref("");
const target = ref("");
const edge = ref<PaneEdge>("right");
const title = computed(() =>
  mode.value === "tab"
    ? t("layoutUi.rename")
    : mode.value === "move"
      ? t("layoutUi.movePane")
      : t("layoutUi.allTabs"),
);
let observer: ResizeObserver | undefined;
let displayObserver: MutationObserver | undefined;
let returnFocus: HTMLElement | null = null;
let tabsObserver: ResizeObserver | undefined;
let tabsFrame = 0;
let widthFrame = 0;
function measureTabs() {
  overflowing.value =
    !!tablist.value &&
    !!tabNavigation.value &&
    tablist.value.scrollWidth > tabNavigation.value.clientWidth + 1;
}
function revealActiveTab() {
  tablist.value
    ?.querySelector<HTMLElement>('[aria-selected="true"]')
    ?.closest(".topic-tab")
    ?.scrollIntoView({ block: "nearest", inline: "nearest" });
}
onMounted(() => {
  if (props.mobile) {
    const readDisplay = () => {
      const { displayDivision, displayBar } = document.documentElement.dataset;
      division.value = displayDivision;
      if (display.value) foldingDisplay.value = true;
      bar.value = displayBar;
      // Switching Split View sides can move the workspace without resizing it.
      if (observer && root.value) {
        observer.unobserve(root.value);
        observer.observe(root.value);
      }
    };
    displayObserver = new MutationObserver(readDisplay);
    displayObserver.observe(document.documentElement, {
      attributeFilter: ["data-display-division", "data-display-bar"],
    });
    readDisplay();
  }
  observer = new ResizeObserver(([entry]) => {
    if (!entry) return;
    cancelAnimationFrame(widthFrame);
    widthFrame = requestAnimationFrame(() => {
      const box = entry.target.getBoundingClientRect();
      const { x, y, width, height } = entry.contentRect;
      // Full-bleed panes absorb the bottom inset only while compact. Measure
      // against the height available after tiling in either presentation.
      const edge = props.mobile
        ? getComputedStyle(entry.target).getPropertyValue(
            "--workspace-edge-bottom",
          )
        : "";
      area.value = {
        x: box.left + (x ?? 0),
        y: box.top + (y ?? 0),
        width,
        height: height - (Number.parseFloat(edge) || 0),
      };
    });
  });
  if (root.value) observer.observe(root.value);
  tabsObserver = new ResizeObserver(() => {
    cancelAnimationFrame(tabsFrame);
    tabsFrame = requestAnimationFrame(() => {
      measureTabs();
      revealActiveTab();
    });
  });
  if (tabNavigation.value) tabsObserver.observe(tabNavigation.value);
  document.fonts?.addEventListener("loadingdone", measureTabs);
  measureTabs();
});
onBeforeUnmount(() => {
  observer?.disconnect();
  displayObserver?.disconnect();
  tabsObserver?.disconnect();
  cancelAnimationFrame(tabsFrame);
  cancelAnimationFrame(widthFrame);
  document.fonts?.removeEventListener("loadingdone", measureTabs);
  dialog.value?.close();
});
watch(overflowing, (visible) => {
  if (
    !visible &&
    document.activeElement === root.value?.querySelector(".all-tabs")
  )
    void nextTick(focusActiveTab);
});
watch(
  tabNavigation,
  (element, previous) => {
    if (previous) tabsObserver?.unobserve(previous);
    if (element) tabsObserver?.observe(element);
  },
  { flush: "post" },
);
watch(
  [
    () => props.state.activeTabId,
    narrow,
    () =>
      props.state.tabs
        .map(
          (item) =>
            `${item.id}:${tabName(item)}:${tabHasActivity(item.id)}:${unreadTabs.value.has(item.id)}`,
        )
        .join("|"),
  ],
  async () => {
    dragging.value = null;
    await nextTick();
    measureTabs();
    revealActiveTab();
  },
);
let pendingLayoutActions = 0;
watch([single, narrow, lonePane], async () => {
  dragging.value = null;
  if (pendingLayoutActions) return;
  const focused = document.activeElement as HTMLElement | null;
  if (!focused || !root.value?.contains(focused)) return;
  const pane = focused.closest<HTMLElement>("[data-pane]");
  const header = focused.closest(".maximized-pane-header");
  await nextTick();
  if (
    focused.isConnected &&
    (!pane || !single.value || pane.dataset.pane === focusPane.value?.id)
  )
    return;
  if (pane || header) focusPaneHeader();
  else focusActiveTab();
});
watch(mode, () => {
  if (dialog.value?.open) void nextTick(focusDialog);
});
function focusDialog() {
  if (mode.value === "all" && overviewFocus.value) {
    const trigger = dialog.value?.querySelector<HTMLElement>(
      `[data-tab-actions="${CSS.escape(overviewFocus.value)}"] > button`,
    );
    if (trigger) {
      trigger.focus();
      return;
    }
  }
  const allTarget =
    props.state.tabs.length === 1 &&
    focusPane.value &&
    currentEntry(focusPane.value.navigation).target.kind === "empty"
      ? ".sheet-new-tab"
      : '.tab-sheet-select[aria-current="true"]';
  dialog.value
    ?.querySelector<HTMLElement>(
      mode.value === "all" ? allTarget : "input, [role=combobox]",
    )
    ?.focus();
}
function openOverview(event: MouseEvent) {
  returnFocus = event.currentTarget as HTMLElement;
  returnFocus.focus();
  mode.value = "all";
  overviewFocus.value = "";
  dialog.value?.showModal();
  void nextTick(focusDialog);
}
function togglePaneMenu(paneId: string, source: Event | HTMLElement) {
  const anchor =
    source instanceof HTMLElement
      ? source
      : (source.currentTarget as HTMLElement);
  if (source instanceof MouseEvent && paneMenu.value?.anchor === anchor) {
    closePaneMenu(true);
    return;
  }
  paneMenu.value = {
    paneId,
    anchor,
    initialFocus:
      source instanceof KeyboardEvent && source.key === "ArrowUp"
        ? "last"
        : "first",
  };
}
function closePaneMenu(restore = false) {
  if (restore) paneMenu.value?.anchor.focus({ preventScroll: true });
  paneMenu.value = undefined;
}
async function openMove(paneId: string) {
  returnFocus = paneMenu.value?.anchor ?? null;
  selectedPane.value = paneId;
  target.value = paneIds.value.find((id) => id !== paneId) ?? "";
  edge.value = "right";
  mode.value = "move";
  await nextTick();
  dialog.value?.showModal();
  focusDialog();
}
function renameTab(
  id: string,
  origin: "surface" | "all",
  trigger: HTMLElement,
) {
  const item = props.state.tabs.find((item) => item.id === id);
  if (!item) return;
  if (origin === "surface") returnFocus = trigger;
  renameOrigin.value = origin;
  selectedTab.value = id;
  name.value = tabName(item);
  mode.value = "tab";
  dialog.value?.showModal();
  void nextTick(() => {
    const field = dialog.value?.querySelector<HTMLInputElement>("input");
    field?.focus();
    field?.select();
  });
}
function recordIntent(intent: LayoutIntent, control = "button") {
  const limit = layoutLimit(props.state, intent);
  if (limit) {
    limitError.value = limit;
    return false;
  }
  const context = diagnosticsFor(props.workspaceId).action(
    layoutAction(intent),
    control,
    "layout",
  );
  if (context) emit("intent", intent, context);
  else emit("intent", intent);
  return true;
}
function dismissLimitError() {
  const anchor = limitPaneAnchor;
  limitPaneAnchor = undefined;
  limitError.value = undefined;
  void nextTick(() => {
    if (dialog.value?.open) focusDialog();
    else if (anchor?.isConnected) anchor.focus({ preventScroll: true });
    else focusActiveTab();
  });
}
function saveName() {
  if (!editedTab.value) return;
  void runLayoutAction(
    {
      type: "rename-tab",
      tabId: editedTab.value.id,
      name:
        name.value.trim() === tabName(editedTab.value)
          ? editedTab.value.name
          : name.value,
    },
    "rename",
  );
  close();
}
function closeTab(id: string) {
  const index = props.state.tabs.findIndex((item) => item.id === id);
  overviewFocus.value =
    props.state.tabs[index + 1]?.id ?? props.state.tabs[index - 1]?.id ?? "";
  void runLayoutAction({ type: "close-tab", tabId: id }, "button");
}
function close() {
  if (mode.value === "tab" && renameOrigin.value === "all") {
    overviewFocus.value = selectedTab.value;
    mode.value = "all";
  } else dismiss(true);
}
function dismiss(restoreFocus: boolean) {
  dialog.value?.close();
  if (!restoreFocus) return;
  void nextTick(() => {
    if (returnFocus?.isConnected) returnFocus.focus();
    else focusActiveTab();
  });
}
function act(action: LayoutIntent) {
  if (action.type === "split") {
    void runLayoutAction(
      { type: "split-pane", edge: action.edge, paneId: action.paneId },
      "menu",
    );
    return;
  }
  if (action.type === "close-pane") {
    void runLayoutAction({ type: "close-pane", paneId: action.paneId }, "menu");
    return;
  }
  if (action.type === "new-tab" || action.type === "select-tab") {
    void runLayoutAction(
      action.type === "new-tab" ? { type: "create-tab" } : action,
      "menu",
    );
    return;
  }
  if (
    action.type === "reopen-tab" ||
    action.type === "close-all-tabs" ||
    action.type === "close-other-tabs" ||
    action.type === "maximize"
  ) {
    void runLayoutAction(action, "menu");
    return;
  }
  if (!recordIntent(action, "menu")) return;
  dismiss(false);
  void nextTick(() => {
    const paneAction = ["move", "maximize", "open", "history"].includes(
      action.type,
    );
    if (paneAction && tab.value) focusPaneHeader();
    else focusActiveTab();
  });
}
function paneAction(action: LayoutIntent) {
  if (action.type === "close-pane") {
    void runLayoutAction(
      { type: "close-pane", paneId: action.paneId },
      "button",
    );
    return;
  }
  if (action.type === "history") {
    void runLayoutAction(action, "pane");
    return;
  }
  if (!recordIntent(action, "pane")) return;
  if (action.type === "open" || action.type === "move")
    void nextTick(() =>
      focusPaneHeader("paneId" in action ? action.paneId : undefined),
    );
}
function activePanel() {
  return root.value?.querySelector(".topic-panel:not([hidden])");
}
function focusPaneHeader(id = tab.value?.activePaneId) {
  if (lonePane.value) {
    focusActiveTab();
    return;
  }
  activePanel()
    ?.querySelector<HTMLElement>(
      tab.value?.maximizedPaneId
        ? ".maximized-pane-title"
        : narrow.value
          ? '.pane-pager [aria-current="true"]'
          : `[data-pane="${CSS.escape(id ?? "")}"] .pane-title`,
    )
    ?.focus({ preventScroll: true });
}
function focusActiveTab() {
  (
    tablist.value?.querySelector<HTMLElement>('[aria-selected="true"]') ??
    root.value?.querySelector<HTMLElement>(".mobile-tab-trigger, .new-tab")
  )?.focus({ preventScroll: true });
}
async function runLayoutAction(
  action: LayoutAction,
  control: string,
  isCurrent?: () => boolean,
) {
  pendingLayoutActions++;
  try {
    return await applyLayoutAction(action, control, isCurrent);
  } finally {
    pendingLayoutActions--;
  }
}
async function applyLayoutAction(
  action: LayoutAction,
  control: string,
  isCurrent?: () => boolean,
): Promise<LayoutActionResult> {
  const anchor =
    action.type === "split-pane" ? paneMenu.value?.anchor : undefined;
  const reordering =
    action.type === "reorder-tab" || action.type === "move-active-tab";
  const focused = reordering ? document.activeElement : null;
  const result = await props.runAction(action, control, isCurrent);
  if (result.status === "limit") {
    if (control !== "plugin") {
      limitPaneAnchor = anchor;
      limitError.value = result.limit;
    }
    return result;
  }
  if (result.status === "unchanged" && action.type === "select-tab") {
    if (control === "menu") dismiss(false);
    await nextTick();
    focusActiveTab();
  }
  if (result.status !== "applied" || action.type === "rename-tab")
    return result;
  if (reordering) {
    await nextTick();
    if (
      focused instanceof HTMLElement &&
      root.value?.contains(focused) &&
      document.activeElement === document.body
    )
      focused.focus({ preventScroll: true });
    return result;
  }
  if (control === "menu") dismiss(false);
  await nextTick();
  const address = result.destination.address;
  if (
    !address ||
    tab.value?.id !== address.tabId ||
    tab.value.activePaneId !== address.paneId ||
    (isCurrent && !isCurrent())
  )
    return result;
  if (
    action.type === "close-tab" &&
    dialog.value?.open &&
    mode.value === "all"
  ) {
    focusDialog();
  } else if (
    action.type === "split-pane" ||
    action.type === "close-pane" ||
    action.type === "close-active-view"
  ) {
    const chooser = activePanel()?.querySelector<HTMLElement>(
      `[data-pane="${CSS.escape(address.paneId)}"] .view-chooser button`,
    );
    if (chooser) chooser.focus({ preventScroll: true });
    else focusPaneHeader(address.paneId);
  } else if (
    action.type === "history" ||
    action.type === "maximize" ||
    action.type === "focus-pane"
  )
    focusPaneHeader(
      action.type === "history"
        ? (action.paneId ?? address.paneId)
        : address.paneId,
    );
  else focusActiveTab();
  return result;
}
function selectTab(id: string, control = "tab") {
  void runLayoutAction({ type: "select-tab", tabId: id }, control);
}
function startTabDrag(event: DragEvent, tabId: string) {
  if (!event.dataTransfer) return;
  event.dataTransfer.setData("application/x-situate-tab", tabId);
  event.dataTransfer.effectAllowed = "move";
  draggedTabId.value = tabId;
}
function clearTabDrag() {
  draggedTabId.value = undefined;
  tabDrop.value = undefined;
}
function tabDropPosition(event: DragEvent) {
  const { left, width } = (
    event.currentTarget as HTMLElement
  ).getBoundingClientRect();
  return event.clientX < left + width / 2 ? "before" : "after";
}
function tabDragOver(event: DragEvent, tabId: string) {
  if (!draggedTabId.value || draggedTabId.value === tabId) return;
  event.preventDefault();
  if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
  const position = tabDropPosition(event);
  if (tabDrop.value?.tabId !== tabId || tabDrop.value.position !== position)
    tabDrop.value = { tabId, position };
}
function tabDragLeave(event: DragEvent, tabId: string) {
  if (
    tabDrop.value?.tabId === tabId &&
    !(
      event.relatedTarget instanceof Node &&
      (event.currentTarget as HTMLElement).contains(event.relatedTarget)
    )
  )
    tabDrop.value = undefined;
}
function dropTab(event: DragEvent, targetTabId: string) {
  const tabId = draggedTabId.value;
  clearTabDrag();
  if (!tabId || tabId === targetTabId) return;
  event.preventDefault();
  void runLayoutAction(
    {
      type: "reorder-tab",
      tabId,
      targetTabId,
      position: tabDropPosition(event),
    },
    "drag",
  );
}
function tabKey(event: KeyboardEvent, index: number) {
  if (event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return;
  const count = props.state.tabs.length;
  let next: number;
  if (event.key === "Home") next = 0;
  else if (event.key === "End") next = count - 1;
  else if (event.key === "ArrowRight") next = (index + 1) % count;
  else if (event.key === "ArrowLeft") next = (index + count - 1) % count;
  else return;
  event.preventDefault();
  selectTab(props.state.tabs[next]!.id, "keyboard");
}
function createTab() {
  void runLayoutAction({ type: "create-tab" }, "button");
}
function tabHasActivity(id: string) {
  return props.hasActivity?.(id) ?? false;
}
function back(): boolean {
  if (limitError.value) {
    dismissLimitError();
    return true;
  }
  if (paneMenu.value) {
    closePaneMenu(true);
    return true;
  }
  if (maximizedHeaders.value[0]?.back()) return true;
  for (const menu of [...overviewMenus.value, surfaceMenu.value]) {
    if (menu?.back()) return true;
  }
  if (dialog.value?.open) {
    close();
    return true;
  }
  if (draggedTabId.value) {
    clearTabDrag();
    return true;
  }
  if (dragging.value) {
    dragging.value = null;
    return true;
  }
  return false;
}
watch(
  [
    () => props.state.activeTabId,
    () => paneIds.value.includes(selectedPane.value),
  ],
  ([activeId, hasSource], [previousId]) => {
    if (
      dialog.value?.open &&
      mode.value === "move" &&
      (activeId !== previousId || !hasSource)
    )
      dismiss(false);
  },
);
watch(
  [() => tab.value?.id, paneIds, single, narrow, () => focusPane.value?.id],
  ([tabId], [previousTabId]) => {
    const open = paneMenu.value;
    if (
      open &&
      (tabId !== previousTabId ||
        !open.anchor.isConnected ||
        !paneIds.value.includes(open.paneId) ||
        (single.value && open.paneId !== focusPane.value?.id))
    )
      closePaneMenu();
  },
  { flush: "post" },
);
defineExpose({
  headerInsets,
  back,
  focusPaneHeader,
  promptRename() {
    const anchor = root.value?.querySelector<HTMLElement>(
      '.topic-tab-select[aria-selected="true"], .mobile-tab-trigger',
    );
    if (!tab.value || !anchor) return false;
    renameTab(tab.value.id, "surface", anchor);
    return true;
  },
  openInNewTab: (
    target: ViewTarget,
    presentation?: PresentationValue,
    isCurrent?: () => boolean,
  ) =>
    runLayoutAction(
      { type: "create-tab", target, presentation },
      isCurrent ? "pane" : "sidebar",
      isCurrent,
    ),
  runShortcut: (action: LayoutAction, isCurrent?: () => boolean) =>
    runLayoutAction(action, "keyboard", isCurrent),
  runPluginAction: (action: LayoutAction, isCurrent: () => boolean) =>
    runLayoutAction(action, "plugin", isCurrent),
});
</script>

<template>
  <main
    ref="root"
    class="topic-window"
    :class="{
      'narrow-tabs': narrow,
      'lone-pane': lonePane,
      'book-tabs': presentation.bookEdge,
      'inset-tabs': headerInsets,
    }"
    :style="windowStyle"
    @keydown.esc="dragging = null"
  >
    <header class="tab-header" :class="{ 'mobile-topbar': narrow }">
      <SituateIconButton
        v-if="showNavigation"
        class="open-navigation"
        :class="{ 'has-unread': hasUnread }"
        :aria-description="hasUnread ? t('navigation.unreadChats') : undefined"
        :aria-controls="navigationId"
        :aria-expanded="navigationOpen"
        icon="menu"
        :label="t('navigation.openNavigation')"
        @click="emit('navigation', $event)"
      />
      <div v-if="!narrow" ref="tabNavigation" class="tab-navigation">
        <div
          v-if="tab"
          ref="tablist"
          class="topic-tabs"
          role="tablist"
          :aria-label="t('layoutUi.tabs')"
          aria-orientation="horizontal"
        >
          <div
            v-for="(item, index) in state.tabs"
            :key="item.id"
            role="presentation"
            class="topic-tab"
            :class="{ selected: state.activeTabId === item.id }"
            :data-drop-position="
              tabDrop?.tabId === item.id ? tabDrop.position : undefined
            "
            @dragover="tabDragOver($event, item.id)"
            @dragleave="tabDragLeave($event, item.id)"
            @drop="dropTab($event, item.id)"
            @mousedown.middle.prevent="closeTab(item.id)"
          >
            <SituateButton
              variant="plain"
              :id="`${instanceId}-topic-${item.id}`"
              class="topic-tab-select"
              :class="{ 'has-unread': unreadTabs.has(item.id) }"
              :aria-description="
                unreadTabs.has(item.id)
                  ? t('navigation.unreadReply')
                  : undefined
              "
              role="tab"
              :aria-selected="state.activeTabId === item.id"
              :aria-controls="`${instanceId}-panel-${item.id}`"
              :tabindex="state.activeTabId === item.id ? 0 : -1"
              :title="t('layoutUi.title', { title: tabName(item) })"
              :draggable="multipleTabs"
              @dragstart="startTabDrag($event, item.id)"
              @dragend="clearTabDrag"
              @click="selectTab(item.id)"
              @dblclick="
                renameTab(
                  item.id,
                  'surface',
                  $event.currentTarget as HTMLElement,
                )
              "
              @keydown="tabKey($event, index)"
            >
              <span data-localization-content="user">{{ tabName(item) }}</span>
              <UnreadDot v-if="unreadTabs.has(item.id)" />
              <WorkingIndicator
                v-if="tabHasActivity(item.id)"
                :label="t('layoutUi.working')"
              />
            </SituateButton>
            <SituateButton
              variant="plain"
              type="button"
              class="tab-close"
              :tabindex="state.activeTabId === item.id ? 0 : -1"
              :aria-label="
                t('layoutUi.namedCloseTab', { title: tabName(item) })
              "
              :title="t('layoutUi.closeTab')"
              :shortcut="
                state.activeTabId === item.id
                  ? shortcut?.('layout.close-tab')
                  : undefined
              "
              shortcut-placement="tooltip"
              @click="closeTab(item.id)"
            >
              <SituateIcon name="close" />
            </SituateButton>
          </div>
        </div>
        <SituateIconButton
          v-if="overflowing"
          class="all-tabs"
          icon="chevron"
          :label="t('layoutUi.allTabs')"
          @click="openOverview"
        />
      </div>
      <div
        v-else-if="tab"
        class="mobile-tabs"
        :role="multipleTabs ? undefined : 'tablist'"
        :aria-label="t('layoutUi.tabs')"
      >
        <SituateButton
          variant="plain"
          :id="multipleTabs ? undefined : `${instanceId}-topic-${tab.id}`"
          class="mobile-tab-trigger"
          :class="{ 'has-unread': unreadTabs.has(tab.id) }"
          :aria-description="
            unreadTabs.has(tab.id) ? t('navigation.unreadReply') : undefined
          "
          :role="multipleTabs ? undefined : 'tab'"
          :aria-selected="multipleTabs ? undefined : true"
          :aria-controls="
            multipleTabs ? undefined : `${instanceId}-panel-${tab.id}`
          "
          :aria-haspopup="multipleTabs ? 'dialog' : undefined"
          :title="t('layoutUi.title', { title: tabName(tab) })"
          @click="multipleTabs ? openOverview($event) : selectTab(tab.id)"
          @mousedown.middle.prevent="closeTab(tab.id)"
        >
          <span
            :id="`${instanceId}-mobile-active-tab`"
            data-localization-content="user"
            >{{ tabName(tab) }}</span
          >
          <template v-if="multipleTabs"
            ><small>{{ tabCount }}</small
            ><SituateIcon name="chevron"
          /></template>
          <UnreadDot v-if="unreadTabs.has(tab.id)" />
          <WorkingIndicator
            v-if="tabHasActivity(tab.id)"
            :label="t('layoutUi.working')"
          />
        </SituateButton>
      </div>
      <div v-else class="empty-tab-space" />
      <SituateIconButton
        v-if="!narrow || !tab"
        icon="plus"
        :label="t('layoutUi.newTab')"
        class="new-tab"
        :shortcut="shortcut?.('layout.new-tab')"
        @click="createTab"
      />
      <TabActions
        v-if="tab && !narrow"
        ref="surfaceMenu"
        :shortcut="shortcut"
        bulk
        :can-close-others="multipleTabs"
        @close-all="act({ type: 'close-all-tabs' })"
        @close-others="act({ type: 'close-other-tabs', tabId: tab.id })"
        :can-reopen="state.closedTabs.length > 0"
        @reopen="act({ type: 'reopen-tab' })"
        :key="tab.id"
        :label="t('layoutUi.tabOptions')"
        @rename="renameTab(tab.id, 'surface', $event)"
        @close="closeTab(tab.id)"
      />
      <div v-if="tab && focusPane && lonePane" class="surface-pane-actions">
        <PaneControls
          v-if="!narrow"
          :pane="focusPane"
          :title="paneTitle(focusPane)"
          :shortcut="shortcut"
          :options-id="paneMenuId"
          :options-open="paneMenu?.paneId === focusPane.id"
          @history="
            paneAction({
              type: 'history',
              tabId: tab.id,
              paneId: focusPane.id,
              delta: $event,
            })
          "
          @options="togglePaneMenu(focusPane.id, $event)"
        />
        <PaneHistory
          v-else
          :pane="focusPane"
          :shortcut="shortcut"
          @navigate="
            paneAction({
              type: 'history',
              tabId: tab.id,
              paneId: focusPane.id,
              delta: $event,
            })
          "
        />
      </div>
      <TabActions
        v-if="tab && narrow"
        ref="surfaceMenu"
        :shortcut="shortcut"
        bulk
        :can-close-others="multipleTabs"
        @close-all="act({ type: 'close-all-tabs' })"
        @close-others="act({ type: 'close-other-tabs', tabId: tab.id })"
        :can-reopen="state.closedTabs.length > 0"
        @reopen="act({ type: 'reopen-tab' })"
        :key="tab.id"
        surface
        :include-layout="lonePane"
        :label="
          lonePane ? t('layoutUi.surfaceActions') : t('layoutUi.tabOptions')
        "
        @create="createTab"
        @layout="focusPane && togglePaneMenu(focusPane.id, $event)"
        @rename="renameTab(tab.id, 'surface', $event)"
        @close="closeTab(tab.id)"
      />
    </header>
    <div class="topic-workarea">
      <section
        v-for="item in state.tabs"
        :id="`${instanceId}-panel-${item.id}`"
        :key="item.id"
        :hidden="item.id !== tab?.id"
        :role="narrow && multipleTabs ? 'region' : 'tabpanel'"
        :aria-labelledby="
          narrow && multipleTabs
            ? `${instanceId}-mobile-active-tab`
            : `${instanceId}-topic-${item.id}`
        "
        class="topic-panel"
      >
        <MaximizedPaneHeader
          v-if="
            tab?.id === item.id && tab.maximizedPaneId && focusPane && !lonePane
          "
          ref="maximizedHeaders"
          :pane="focusPane"
          :shortcut="shortcut"
          :panes="pagerPanes"
          :options-id="paneMenuId"
          :options-open="paneMenu?.paneId === focusPane.id"
          @select="
            recordIntent({
              type: 'select-pane',
              tabId: tab.id,
              paneId: $event,
            })
          "
          @restore="
            act({ type: 'maximize', tabId: tab.id, paneId: focusPane.id })
          "
          @history="
            paneAction({
              type: 'history',
              tabId: tab.id,
              paneId: focusPane.id,
              delta: $event,
            })
          "
          @options="togglePaneMenu(focusPane.id, $event)"
          @close="
            paneAction({
              type: 'close-pane',
              tabId: tab.id,
              paneId: focusPane.id,
            })
          "
        />
        <div
          v-else-if="tab?.id === item.id && narrow && !lonePane && focusPane"
          class="mobile-pane-header"
        >
          <PaneHistory
            :pane="focusPane"
            :shortcut="shortcut"
            @navigate="
              paneAction({
                type: 'history',
                tabId: tab.id,
                paneId: focusPane.id,
                delta: $event,
              })
            "
          />
          <PanePager
            :key="tab.id"
            :panes="pagerPanes"
            :active="tab.activePaneId"
            :paired="mobile && foldingDisplay"
            @select="
              recordIntent({
                type: 'select-pane',
                tabId: tab.id,
                paneId: $event,
              })
            "
          />
          <SituateIconButton
            icon="more"
            :label="
              t('layoutUi.namedPaneOptions', { title: paneTitle(focusPane) })
            "
            aria-haspopup="menu"
            :aria-expanded="paneMenu?.paneId === focusPane.id"
            :popovertarget="paneMenuId"
            @click.prevent="togglePaneMenu(focusPane.id, $event)"
            @keydown.down.exact.prevent="togglePaneMenu(focusPane.id, $event)"
            @keydown.up.exact.prevent="togglePaneMenu(focusPane.id, $event)"
          />
          <SituateIconButton
            icon="close"
            :label="t('layoutUi.closePane')"
            @click="
              paneAction({
                type: 'close-pane',
                tabId: tab.id,
                paneId: focusPane.id,
              })
            "
          />
        </div>
        <div v-if="visitedTabs.has(item.id)" class="layout-scroll">
          <PaneLayout
            :tab="item"
            :visible="item.id === tab?.id"
            :single="showsSinglePane(item)"
            :fixed-split="item.id === tab?.id ? presentation.split : undefined"
            :focused-pane-id="displayedPaneId(item)"
            :title-for="titleFor"
            :dragging="item.id === tab?.id ? dragging : null"
            :options-id="paneMenuId"
            :options-pane-id="
              item.id === tab?.id ? paneMenu?.paneId : undefined
            "
            :shortcut="shortcut"
            @intent="paneAction"
            @options="togglePaneMenu"
            @drag="dragging = $event"
          >
            <template #pane="slotProps"
              ><slot name="pane" v-bind="slotProps"
            /></template>
          </PaneLayout>
        </div>
      </section>
    </div>
    <SituateMenu
      :id="paneMenuId"
      :open="!!paneMenu"
      :anchor="paneMenu?.anchor"
      :initial-focus="paneMenu?.initialFocus"
      :label="t('layoutUi.paneOptions')"
      @close="closePaneMenu()"
    >
      <template v-if="tab && paneMenu">
        <SituateButton
          variant="plain"
          role="menuitem"
          tabindex="-1"
          :shortcut="
            paneMenu.paneId === tab.activePaneId
              ? shortcut?.('layout.split-right')
              : undefined
          "
          @click="
            act({
              type: 'split',
              tabId: tab.id,
              paneId: paneMenu.paneId,
              edge: 'right',
            })
          "
        >
          {{ t("layoutUi.splitRight") }}
        </SituateButton>
        <SituateButton
          variant="plain"
          role="menuitem"
          tabindex="-1"
          :shortcut="
            paneMenu.paneId === tab.activePaneId
              ? shortcut?.('layout.split-down')
              : undefined
          "
          @click="
            act({
              type: 'split',
              tabId: tab.id,
              paneId: paneMenu.paneId,
              edge: 'bottom',
            })
          "
        >
          {{ t("layoutUi.splitBelow") }}
        </SituateButton>
        <SituateButton
          v-if="!lonePane"
          variant="plain"
          role="menuitem"
          tabindex="-1"
          @click="openMove(paneMenu.paneId)"
        >
          {{ t("layoutUi.movePane") }}
        </SituateButton>
        <SituateButton
          v-if="!narrow && !lonePane"
          variant="plain"
          role="menuitem"
          tabindex="-1"
          :shortcut="
            paneMenu.paneId === tab.activePaneId
              ? shortcut?.('layout.maximize-pane')
              : undefined
          "
          @click="
            act({ type: 'maximize', tabId: tab.id, paneId: paneMenu.paneId })
          "
        >
          {{
            tab.maximizedPaneId === paneMenu.paneId
              ? t("layoutUi.restore")
              : t("layoutUi.maximize")
          }}
        </SituateButton>
        <SituateButton
          v-if="lonePane"
          variant="plain"
          role="menuitem"
          tabindex="-1"
          :shortcut="
            paneMenu.paneId === tab.activePaneId
              ? shortcut?.('layout.close-only-pane')
              : undefined
          "
          @click="
            act({ type: 'close-pane', tabId: tab.id, paneId: paneMenu.paneId })
          "
        >
          {{ t("layoutUi.closePane") }}
        </SituateButton>
      </template>
    </SituateMenu>
    <SituateDialog
      ref="dialogControl"
      :id="`${instanceId}-topic-layout-dialog`"
      class="topic-dialog"
      :class="{ 'mobile-sheet': narrow }"
      :fade-backdrop="!narrow"
      :aria-labelledby="`${instanceId}-topic-dialog-title`"
      @cancel.prevent="close"
      @click="$event.target === dialog && close()"
    >
      <template #header>
        <h2 :id="`${instanceId}-topic-dialog-title`">{{ title }}</h2>
        <SituateIconButton
          icon="close"
          :label="t('layoutUi.close')"
          @click="close"
        />
      </template>
      <form
        v-if="mode === 'tab' && editedTab"
        class="rename-form"
        @submit.prevent="saveName"
      >
        <label :for="`${instanceId}-tab-name`" class="sr-only">{{
          t("layoutUi.nameLabel")
        }}</label>
        <SituateInput
          :id="`${instanceId}-tab-name`"
          v-model="name"
          :placeholder="tabName({ ...editedTab, name: '' })"
        />
        <SituateDialogActions
          ><SituateButton variant="secondary" type="button" @click="close">
            {{ t("layoutUi.cancel") }}</SituateButton
          ><SituateButton variant="primary" type="submit">
            {{ t("layoutUi.save") }}
          </SituateButton>
        </SituateDialogActions>
      </form>
      <form
        v-else-if="mode === 'move' && tab && paneIds.includes(selectedPane)"
        class="move-pane-form"
        @submit.prevent="
          act({
            type: 'move',
            tabId: tab.id,
            paneId: selectedPane,
            targetPaneId: target,
            edge,
          })
        "
      >
        <p class="move-pane-source">
          {{
            t("layoutUi.movingPane", {
              title: paneTitle(paneById(selectedPane)),
            })
          }}
        </p>
        <label :for="`${instanceId}-move-target`">{{
          t("layoutUi.target")
        }}</label
        ><SituateSelect
          :id="`${instanceId}-move-target`"
          :value="target"
          @change="target = ($event.target as HTMLSelectElement).value"
        >
          <option
            v-for="id in paneIds.filter((id) => id !== selectedPane)"
            :key="id"
            :value="id"
          >
            {{
              t("layoutUi.numberedPane", {
                index: paneIds.indexOf(id) + 1,
                title: paneTitle(paneById(id)),
              })
            }}
          </option>
        </SituateSelect>
        <label :for="`${instanceId}-move-position`">{{
          t("layoutUi.position")
        }}</label
        ><SituateSelect
          :id="`${instanceId}-move-position`"
          :value="edge"
          @change="
            edge = ($event.target as HTMLSelectElement).value as PaneEdge
          "
        >
          <option v-for="value in edges" :key="value" :value="value">
            {{ edgeTitle(value) }}
          </option>
        </SituateSelect>
        <SituateDialogActions
          ><SituateButton variant="secondary" type="button" @click="close">
            {{ t("layoutUi.cancel") }}</SituateButton
          ><SituateButton variant="primary" type="submit">
            {{ t("layoutUi.move") }}
          </SituateButton>
        </SituateDialogActions>
      </form>
      <div v-else-if="mode === 'all'" class="all-tab-list">
        <div
          v-for="item in state.tabs"
          :key="item.id"
          class="tab-sheet-row"
          :class="{ 'tab-sheet-row--current': item.id === state.activeTabId }"
        >
          <SituateButton
            variant="plain"
            class="tab-sheet-select"
            :class="{ 'has-unread': unreadTabs.has(item.id) }"
            :aria-description="
              unreadTabs.has(item.id) ? t('navigation.unreadReply') : undefined
            "
            :aria-current="item.id === state.activeTabId ? 'true' : undefined"
            @click="act({ type: 'select-tab', tabId: item.id })"
          >
            <span class="tab-sheet-copy">
              <span class="tab-sheet-title" data-localization-content="user">{{
                tabName(item)
              }}</span>
              <span class="tab-sheet-meta">
                {{
                  paneOrder(item.layout).length === 1
                    ? t("layoutUi.onePane")
                    : t("layoutUi.paneTotal", {
                        count: paneOrder(item.layout).length,
                      })
                }}<template v-if="tabHasActivity(item.id)">
                  · {{ t("layoutUi.working") }}</template
                >
              </span>
            </span>
            <UnreadDot v-if="unreadTabs.has(item.id)" />
            <SituateIcon
              v-if="item.id === state.activeTabId"
              name="check"
              class="tab-sheet-current"
            />
          </SituateButton>
          <TabActions
            ref="overviewMenus"
            class="tab-sheet-options"
            :data-tab-actions="item.id"
            :label="t('layoutUi.namedTabOptions', { title: tabName(item) })"
            @rename="renameTab(item.id, 'all', $event)"
            @close="closeTab(item.id)"
          />
        </div>
        <footer class="tab-overview-actions">
          <SituateButton
            v-if="state.closedTabs.length"
            variant="plain"
            class="sheet-reopen-tab"
            @click="act({ type: 'reopen-tab' })"
          >
            <SituateIcon name="history" />{{ t("layoutUi.reopenTab") }}
          </SituateButton>
          <SituateButton
            variant="secondary"
            size="small"
            class="sheet-new-tab"
            @click="act({ type: 'new-tab' })"
          >
            <SituateIcon name="plus" />{{ t("layoutUi.newTab") }}
          </SituateButton>
        </footer>
      </div>
    </SituateDialog>
    <ErrorDialog
      :open="!!limitError"
      :message="limitMessage"
      @dismiss="dismissLimitError"
    />
  </main>
</template>

<style scoped>
.topic-window {
  min-width: 0;
  min-height: 0;
  height: 100%;
  display: flex;
  flex-direction: column;
  --top-inset: var(--app-safe-area-top, env(safe-area-inset-top, 0px));
  --tab-height: var(--workspace-bar-height, 56px);
  padding-top: var(--top-inset);
  background: var(--app-themed-paper, var(--situate-surface));
}
.inset-tabs {
  padding-top: max(var(--bar-top), calc(var(--top-inset) - var(--tab-height)));
}
.inset-tabs .tab-header {
  min-height: var(--tab-height);
  padding-left: calc(var(--bar-left) + var(--situate-space-3));
  padding-right: calc(var(--bar-right) + var(--situate-space-3));
}
.tab-header {
  display: flex;
  align-items: center;
  flex: 0 0 auto;
  min-height: var(--tab-height);
  padding: 0 var(--situate-space-3);
  gap: var(--situate-space-1);
  border-bottom: 1px solid var(--situate-line);
  background: var(--situate-surface);
}
.tab-header,
.topic-workarea {
  margin-left: var(--division-left, 0px);
  margin-right: var(--division-right, 0px);
}
.book-tabs .tab-navigation {
  max-width: calc(var(--book-edge) - 72px);
  margin-right: auto;
}
.book-tabs .topic-tab-select {
  padding-inline: var(--situate-space-2);
}
.book-tabs .topic-tab:not(.selected) .tab-close {
  display: none;
}
.tab-navigation,
.mobile-tabs,
.empty-tab-space {
  flex: 1;
  min-width: 0;
}
.tab-navigation {
  display: flex;
  align-items: center;
  gap: var(--situate-space-1);
}
.mobile-tabs {
  display: flex;
}
.topic-workarea {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
}
.topic-tabs {
  display: flex;
  align-items: stretch;
  overflow-x: auto;
  min-width: 0;
  flex: 1;
  gap: var(--situate-space-1);
  padding: var(--situate-space-0-5);
}
.surface-pane-actions {
  display: flex;
  align-items: center;
  padding-inline-start: var(--situate-space-2);
  margin-inline-start: var(--situate-space-2);
  border-inline-start: 1px solid var(--situate-line);
}
.topic-tab {
  display: flex;
  align-items: center;
  flex: 0 0 auto;
  min-width: 0;
  max-width: 260px;
  border: 1px solid transparent;
  border-radius: var(--situate-radius-inset);
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
  position: relative;
}
.open-navigation.has-unread {
  position: relative;
}
.open-navigation.has-unread::after {
  content: "";
  position: absolute;
  inset-block-start: 5px;
  inset-inline-end: 5px;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--situate-accent-strong, var(--situate-violet-deep));
}
.topic-tab-select.has-unread > span:first-child,
.mobile-tab-trigger.has-unread > span:first-child,
.has-unread .tab-sheet-title {
  color: var(--situate-ink);
  font-weight: 650;
}
.topic-tab-select {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  flex: 1;
  min-width: 0;
  min-height: 44px;
  padding: var(--situate-space-2) var(--situate-space-3) var(--situate-space-2)
    var(--situate-space-4);
  border: 0;
  border-radius: var(--situate-radius-inset);
  background: transparent;
  color: inherit;
  font: inherit;
}
.topic-tab.selected {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  background: var(--situate-accent-soft, var(--situate-lilac));
  font-weight: 600;
}
.topic-tab::after {
  content: "";
  position: absolute;
  inset: auto 16px 0;
  height: 2px;
  background: var(--situate-accent-strong, var(--situate-violet-deep));
  visibility: hidden;
  pointer-events: none;
}
.topic-tab.selected::after {
  visibility: visible;
}
.topic-tab[data-drop-position]::before {
  content: "";
  position: absolute;
  inset-block: var(--situate-space-1);
  width: 2px;
  background: var(--situate-accent-strong, var(--situate-violet-deep));
  pointer-events: none;
}
.topic-tab[data-drop-position="before"]::before {
  inset-inline-start: -1px;
}
.topic-tab[data-drop-position="after"]::before {
  inset-inline-end: -1px;
}
@media (prefers-reduced-motion: no-preference) {
  .topic-tab::after {
    transform: scaleX(0.35);
  }
  .topic-tab.selected::after {
    transform: scaleX(1);
    transition: transform var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
}
.topic-tab-select > span:first-child {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.tab-close {
  display: grid;
  place-items: center;
  flex: 0 0 32px;
  width: 32px;
  height: 32px;
  margin-inline-end: var(--situate-space-1);
  padding: 0;
  border: 0;
  border-radius: var(--situate-radius-small);
  color: inherit;
  background: transparent;
}
.tab-close:hover {
  background: color-mix(in srgb, var(--situate-ink) 8%, transparent);
}
@media (hover: none), (pointer: coarse) {
  .tab-close {
    flex-basis: 44px;
    width: 44px;
    height: 44px;
  }
}
.topic-panel:not([hidden]) {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;
}
.layout-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: var(--situate-space-3) var(--situate-space-4-5);
}
.move-pane-form .situate-select {
  display: grid;
  width: 100%;
}
.move-pane-source {
  margin: 0 0 var(--situate-space-6);
  font-size: var(--situate-text-small);
  overflow-wrap: anywhere;
}
.topic-dialog form > label:not(.sr-only) {
  display: block;
  margin: var(--situate-space-4) 0 var(--situate-space-2);
  font-size: var(--situate-text-small);
}
.topic-dialog input {
  display: block;
  width: 100%;
  min-height: 48px;
  padding: var(--situate-space-2) var(--situate-space-3);
  border-radius: var(--situate-radius-inset);
}
.all-tab-list {
  display: flex;
  flex-direction: column;
  gap: var(--situate-space-1);
}
.tab-sheet-row {
  display: flex;
  align-items: center;
  gap: var(--situate-space-1);
  padding-inline-end: var(--situate-space-1);
  border-radius: var(--situate-radius-inset);
}
.tab-sheet-row--current {
  background: var(--situate-accent-soft, var(--situate-lilac));
}
.tab-sheet-select {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
  flex: 1;
  min-width: 0;
  min-height: 64px;
  padding: var(--situate-space-2-5) var(--situate-space-3);
  text-align: start;
  border: 0;
  border-radius: var(--situate-radius-inset);
  background: transparent;
  color: var(--situate-ink);
}
.tab-sheet-select:hover {
  background: color-mix(in srgb, var(--situate-ink) 5%, transparent);
}
.tab-sheet-copy {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
  gap: var(--situate-space-0-5);
  overflow-wrap: anywhere;
}
.tab-sheet-title {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
  font-size: var(--situate-text-small);
  font-weight: 600;
  line-height: 1.5;
}
.tab-sheet-meta {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
  font-weight: 400;
  line-height: 1.5;
}
.tab-sheet-current {
  flex: none;
  width: 18px;
  height: 18px;
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.tab-overview-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2);
  margin-top: var(--situate-space-3);
  padding-top: var(--situate-space-4);
  border-top: 1px solid var(--situate-line);
}
.tab-overview-actions button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: var(--situate-space-2);
}
.sheet-reopen-tab {
  min-height: 44px;
  padding: var(--situate-space-2);
  border: 0;
  border-radius: var(--situate-radius-inset);
  background: transparent;
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
  font-weight: 600;
  line-height: 1.55;
}
.sheet-reopen-tab:hover {
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-ink);
}
.sheet-new-tab {
  margin-inline-start: auto;
}
.tab-overview-actions svg {
  flex: none;
  width: 18px;
  height: 18px;
}
.mobile-topbar {
  display: flex;
  align-items: center;
  flex: 0 0 auto;
  min-height: 48px;
  padding: 0 var(--situate-space-1-5);
  gap: var(--situate-space-1);
  border-bottom: 1px solid var(--situate-line);
}
.mobile-tab-trigger {
  flex: 1;
  min-width: 0;
  min-height: 44px;
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  border: 0;
  padding: var(--situate-space-2) var(--situate-space-1);
  background: transparent;
  text-align: start;
  font-size: var(--situate-text-small);
  font-weight: 600;
}
.mobile-tab-trigger > span:first-child {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.mobile-tab-trigger > small {
  flex-shrink: 0;
  font-size: var(--situate-text-fine);
  color: var(--situate-muted);
  font-weight: 400;
}
.mobile-tab-trigger > svg {
  flex-shrink: 0;
  width: 14px;
  height: 14px;
}
.mobile-pane-header {
  display: flex;
  align-items: center;
  flex: 0 0 auto;
  border-bottom: 1px solid var(--situate-line);
  background: var(--situate-surface);
}
.mobile-pane-header .pane-pager {
  flex: 1;
}
.narrow-tabs .layout-scroll,
.lone-pane .layout-scroll {
  padding: 0;
}
.lone-pane {
  background: var(--situate-surface);
}
.mobile-topbar .surface-pane-actions {
  padding-inline-start: var(--situate-space-1);
  margin-inline-start: 0;
}
.topic-dialog.mobile-sheet[open] {
  top: calc(var(--app-viewport-top, 0px) + var(--app-viewport-height, 100dvh));
  bottom: auto;
  transform: translateY(-100%);
  margin-block: 0;
  width: min(100%, 520px);
  max-width: 100%;
  max-height: max(0px, calc(var(--app-viewport-height, 100dvh) - 12px));
  padding: var(--situate-space-6);
  padding-bottom: max(
    24px,
    var(--app-safe-area-bottom, env(safe-area-inset-bottom, 0px))
  );
  border-radius: var(--situate-radius-dialog) var(--situate-radius-dialog) 0 0;
}
</style>
