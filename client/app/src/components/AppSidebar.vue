<script setup lang="ts">
import { t } from "@situate/localization";
import type { ConversationSummary } from "../ai/conversation-record";
import ConversationListItem from "./ConversationListItem.vue";
import { computed, nextTick, useId, ref, useTemplateRef, watch } from "vue";
import {
  SituateButton,
  SituateMenu,
  SituateIcon,
  SituateIconButton,
  SituateDisclosure,
  SituateLoading,
  type IconName,
  type ShortcutHint,
} from "@situate/ui";
import wordmark from "../../../../design/brand/assets/wordmark.svg";
import lightWordmark from "../../../../design/brand/assets/wordmark-light.svg";
import type { BrandAssets } from "../settings/theme-tokens";
import { viewActionId, type BuiltinActionId } from "../layout/shortcuts";
import {
  displayWorkspaceName,
  isIosProviderWorkspace,
  type Workspace,
} from "../workspaces/api";

const props = withDefaults(
  defineProps<{
    drawer?: boolean;
    brandAssets?: BrandAssets;
    workspaceName?: string;
    openWorkspaces?: Workspace[];
    currentWorkspaceId?: string;
    mobile?: boolean;
    filesActive?: boolean;
    settingsActive?: boolean;
    pluginsAvailable?: boolean;
    pluginsActive?: boolean;
    conversations?: ConversationSummary[];
    archiveRetries?: ReadonlyMap<string, boolean>;
    archiveFeedback?: string;
    selectedConversation?: string;
    conversationsLoading?: boolean;
    conversationsLoaded?: boolean;
    conversationsHaveMore?: boolean;
    archive?: {
      open: boolean;
      loaded: boolean;
      loading: boolean;
      hasMore: boolean;
    };
    conversationCreating?: boolean;
    conversationRunning?: (id: string) => boolean;
    conversationUnread?: (id: string) => boolean;
    availableViews?: { id: string; title: string; icon: IconName }[];
    pinnedViews?: readonly string[];
    activeView?: string;
    shortcut?: (id: BuiltinActionId) => ShortcutHint | undefined;
  }>(),
  {
    drawer: false,
    workspaceName: "",
    openWorkspaces: () => [],
    currentWorkspaceId: "",
    mobile: false,
    filesActive: false,
  },
);
function viewShortcut(viewId: string) {
  const action = viewActionId(viewId);
  return action ? props.shortcut?.(action) : undefined;
}

const emit = defineEmits<{
  close: [];
  collapse: [];
  workspaces: [];
  closeWorkspace: [];
  openWorkspace: [id: string];
  files: [];
  connect: [];
  plugins: [];
  conversation: [id: string];
  conversationInNewTab: [id: string];
  archive: [id: string, archived: boolean];
  newConversation: [];
  newConversationInNewTab: [];
  archiveOpen: [open: boolean];
  moreConversations: [archived: boolean, afterLoad?: () => Promise<void>];
  view: [id: string];
  viewInNewTab: [id: string];
  pin: [id: string];
}>();
const menuOpen = ref(false);
const moreOpen = ref(false);
const initialListLoading = computed(
  () =>
    !!props.conversationsLoading &&
    !props.conversationsLoaded &&
    !props.conversations?.length,
);
const activeConversations = computed(() =>
  (props.conversations ?? []).filter((item) => !item.archived),
);
const archivedConversations = computed(() =>
  (props.conversations ?? []).filter((item) => item.archived),
);
function numberedTitles(conversations: ConversationSummary[]) {
  const groups = new Map<string, string[]>();
  for (const { id, title } of conversations) {
    const label = title.replace(/\s+/gu, " ").trim() || t("navigation.newChat");
    const ids = groups.get(label);
    if (ids) ids.push(id);
    else groups.set(label, [id]);
  }
  const labels = new Map<string, string>();
  for (const [title, ids] of groups) {
    if (ids.length < 2) continue;
    ids.sort((left, right) => {
      if (left === right) return 0;
      return left < right ? -1 : 1;
    });
    let index = 0;
    for (const id of ids) {
      let label: string;
      do {
        label = t("chat.numberedTitle", { index: ++index, title });
      } while (groups.has(label));
      labels.set(id, label);
    }
  }
  return labels;
}
const activeTitles = computed(() => numberedTitles(activeConversations.value));
const archivedTitles = computed(() =>
  numberedTitles(archivedConversations.value),
);
const archiveListId = useId();
const archiveList = useTemplateRef<HTMLUListElement>("archiveList");
function loadOlderConversations(event: MouseEvent) {
  if (props.archive?.loading) return;
  const trigger = event.currentTarget as HTMLButtonElement;
  const list = archiveList.value;
  if (!list || trigger !== document.activeElement) {
    emit("moreConversations", true);
    return;
  }
  const visible = new Set(archivedConversations.value.map((item) => item.id));
  emit("moreConversations", true, async () => {
    await nextTick();
    if (archiveList.value !== list || !props.archive?.open) return;
    const focused = document.activeElement;
    if (
      focused !== trigger &&
      (trigger.isConnected || focused !== document.body)
    )
      return;
    const firstNew = archivedConversations.value.findIndex(
      (item) => !visible.has(item.id),
    );
    list.children[firstNew]
      ?.querySelector<HTMLButtonElement>(".conversation-destination")
      ?.focus();
  });
}
const viewListId = useId();
const navigation = useTemplateRef<HTMLElement>("navigation");
const pinnedChoices = computed(() =>
  (props.pinnedViews ?? []).flatMap(
    (id) => props.availableViews?.filter((view) => view.id === id) ?? [],
  ),
);
function isPinned(viewId: string): boolean {
  return props.pinnedViews?.includes(viewId) ?? false;
}
const additionalViews = computed(() =>
  (props.availableViews ?? []).filter((view) => !isPinned(view.id)),
);
const hasMore = computed(
  () => pinnedChoices.value.length > 0 && additionalViews.value.length > 0,
);
const visibleViews = computed(() => {
  if (!pinnedChoices.value.length) return additionalViews.value;
  return moreOpen.value
    ? [...pinnedChoices.value, ...additionalViews.value]
    : pinnedChoices.value;
});
watch(hasMore, (value) => {
  if (!value) moreOpen.value = false;
});
watch(
  () => props.currentWorkspaceId,
  () => {
    moreOpen.value = false;
  },
);
async function pin(id: string): Promise<void> {
  if (!pinnedChoices.value.length || isPinned(id)) moreOpen.value = true;
  emit("pin", id);
  await nextTick();
  Array.from(
    navigation.value?.querySelectorAll<HTMLButtonElement>("[data-view-pin]") ??
      [],
  )
    .find((button) => button.dataset.viewPin === id)
    ?.focus();
}
const workspaceTriggerControl = useTemplateRef<
  InstanceType<typeof SituateButton>
>("workspaceTriggerControl");
const workspaceTrigger = computed(() => workspaceTriggerControl.value?.element);
const menuId = useId();
const initialFocus = ref<"first" | "last">("first");
function toggleMenu(): void {
  initialFocus.value = "first";
  menuOpen.value = !menuOpen.value;
}
function showMenu(last = false): void {
  initialFocus.value = last ? "last" : "first";
  menuOpen.value = true;
}
function dismissMenu(): void {
  menuOpen.value = false;
}
function select(action: "workspaces" | "closeWorkspace"): void {
  dismissMenu();
  if (action === "workspaces") emit("workspaces");
  else emit("closeWorkspace");
}
function openWorkspace(id: string): void {
  dismissMenu();
  emit("openWorkspace", id);
}

const views = computed<{ label: string; icon: IconName }[]>(() => [
  { label: t("navigation.myDay"), icon: "sun" },
  { label: t("navigation.calendar"), icon: "calendar" },
  { label: t("navigation.tasks"), icon: "tasks" },
  { label: t("navigation.notes"), icon: "notes" },
]);
</script>

<template>
  <nav
    ref="navigation"
    class="app-sidebar"
    :aria-label="t('navigation.workspaceNavigation')"
  >
    <div class="sidebar-brand">
      <div class="workspace-picker">
        <SituateButton
          variant="plain"
          ref="workspaceTriggerControl"
          class="workspace-menu"
          type="button"
          :aria-label="t('navigation.workspaceMenu')"
          aria-haspopup="menu"
          :aria-expanded="menuOpen"
          :aria-controls="menuId"
          :popovertarget="menuId"
          @click.prevent="toggleMenu"
          @keydown.down.prevent="showMenu()"
          @keydown.up.prevent="showMenu(true)"
        >
          <img
            :src="brandAssets === 'on-dark' ? lightWordmark : wordmark"
            width="104"
            height="32"
            :alt="t('navigation.situate')"
          />
          <SituateIcon name="chevron" />
        </SituateButton>
        <SituateMenu
          :id="menuId"
          :open="menuOpen"
          :anchor="workspaceTrigger"
          :initial-focus="initialFocus"
          :label="t('navigation.workspace')"
          class="workspace-actions"
          @close="dismissMenu"
        >
          <SituateButton
            variant="plain"
            type="button"
            role="menuitem"
            tabindex="-1"
            @click="select('workspaces')"
          >
            <SituateIcon name="folder" />{{ t("navigation.openWorkspace") }}
          </SituateButton>
          <div
            v-if="openWorkspaces.length"
            role="group"
            :aria-label="t('workspace.openWorkspaces')"
          >
            <p class="workspace-menu-label" aria-hidden="true">
              {{ t("workspace.openWorkspaces") }}
            </p>
            <SituateButton
              variant="plain"
              v-for="workspace in openWorkspaces"
              :key="workspace.id"
              type="button"
              role="menuitem"
              tabindex="-1"
              :class="{
                'current-workspace': workspace.id === currentWorkspaceId,
              }"
              :aria-current="
                workspace.id === currentWorkspaceId ? 'true' : undefined
              "
              @click="openWorkspace(workspace.id)"
            >
              <SituateIcon name="workspace" />
              <span
                ><span data-localization-content="user">{{
                  displayWorkspaceName(workspace)
                }}</span
                ><small>{{
                  workspace.id === currentWorkspaceId
                    ? mobile
                      ? t("navigation.currentWorkspace")
                      : t("navigation.thisWindow")
                    : mobile
                      ? t("navigation.openWorkspaceDetail")
                      : t("navigation.anotherWindow")
                }}</small></span
              >
            </SituateButton>
          </div>
          <div
            class="workspace-close"
            role="group"
            :aria-label="t('navigation.currentWorkspaceActions')"
          >
            <SituateButton
              variant="plain"
              type="button"
              role="menuitem"
              tabindex="-1"
              @click="select('closeWorkspace')"
            >
              <SituateIcon name="close" />{{ t("workspace.closeWorkspace") }}
            </SituateButton>
          </div>
        </SituateMenu>
      </div>
      <SituateIconButton
        v-if="drawer"
        autofocus
        icon="close"
        :label="t('navigation.closeNavigation')"
        @click="$emit('close')"
      />
      <SituateIconButton
        v-else
        class="collapse-navigation"
        icon="collapse"
        :label="t('navigation.collapseSidebar')"
        @click="emit('collapse')"
      />
    </div>

    <div v-if="drawer" class="workspace-context">
      <p
        v-if="workspaceName"
        class="workspace-name"
        data-localization-content="user"
        :title="t('workspace.nameLabel', { name: workspaceName })"
      >
        {{ workspaceName }}
      </p>
    </div>
    <div class="sidebar-content">
      <section :aria-label="t('navigation.views')">
        <div class="section-heading views-heading">
          <h2 class="section-label">{{ t("navigation.views") }}</h2>
          <SituateButton
            v-if="hasMore"
            variant="ghost"
            size="small"
            class="more-views"
            :aria-expanded="moreOpen"
            :aria-controls="viewListId"
            @click="moreOpen = !moreOpen"
          >
            <span class="more-views-content">
              {{ t(moreOpen ? "navigation.less" : "navigation.more") }}
              <SituateIcon name="chevron" />
            </span>
          </SituateButton>
        </div>
        <ul v-if="availableViews" :id="viewListId" class="nav-list">
          <li v-for="view in visibleViews" :key="view.id" class="pinnable-view">
            <SituateButton
              variant="plain"
              type="button"
              class="nav-destination"
              :aria-current="activeView === view.id ? 'page' : undefined"
              :shortcut="viewShortcut(view.id)"
              shortcut-placement="tooltip"
              :title="viewShortcut(view.id) ? view.title : undefined"
              @click="emit('view', view.id)"
              @mousedown.middle.prevent="emit('viewInNewTab', view.id)"
            >
              <SituateIcon :name="view.icon" /><span
                data-localization-content="user"
                >{{ view.title }}</span
              >
            </SituateButton>
            <SituateIconButton
              icon="pin"
              class="view-pin"
              :label="
                t(isPinned(view.id) ? 'layoutHost.unpin' : 'layoutHost.pin', {
                  title: view.title,
                })
              "
              :data-view-pin="view.id"
              :aria-pressed="isPinned(view.id)"
              @click="pin(view.id)"
            />
          </li>
        </ul>
        <template v-else>
          <ul class="nav-list">
            <li v-for="view in views" :key="view.icon">
              <SituateButton
                variant="plain"
                type="button"
                class="nav-destination"
                disabled
                :title="t('navigation.viewUnavailable', { name: view.label })"
                :aria-description="
                  t('navigation.viewUnavailable', { name: view.label })
                "
              >
                <SituateIcon :name="view.icon" />
                <span>{{ view.label }}</span>
              </SituateButton>
            </li>
            <li>
              <SituateButton
                variant="plain"
                type="button"
                class="nav-destination"
                :aria-current="filesActive ? 'page' : undefined"
                :shortcut="shortcut?.('navigation.files')"
                shortcut-placement="tooltip"
                :title="
                  shortcut?.('navigation.files')
                    ? t('navigation.files')
                    : undefined
                "
                @click="emit('files')"
                @mousedown.middle.prevent="emit('viewInNewTab', 'files')"
              >
                <SituateIcon name="folder" /><span>{{
                  t("navigation.files")
                }}</span>
              </SituateButton>
            </li>
          </ul>
        </template>
      </section>

      <section
        v-if="!isIosProviderWorkspace(currentWorkspaceId)"
        class="conversations"
        :aria-label="t('navigation.conversations')"
      >
        <div class="section-heading">
          <h2 class="section-label">{{ t("navigation.conversations") }}</h2>
          <!-- Chromium on Linux can paste the primary selection on middle-button release. -->
          <SituateIconButton
            icon="plus"
            :label="t('navigation.newChat')"
            :disabled="!currentWorkspaceId || conversationsLoading"
            :busy="conversationCreating"
            :shortcut="
              conversationCreating ? undefined : shortcut?.('chat.new')
            "
            @click="emit('newConversation')"
            @mousedown.middle.prevent
            @mouseup.middle.prevent
            @auxclick.middle.prevent="emit('newConversationInNewTab')"
          />
        </div>
        <SituateLoading
          class="conversation-loading"
          placement="inline"
          :pending="initialListLoading"
          :label="t('navigation.loadingConversations')"
        />
        <ul
          v-if="activeConversations.length"
          class="nav-list"
          :aria-busy="conversationsLoading || undefined"
        >
          <li
            v-for="item in activeConversations"
            :key="`${currentWorkspaceId}:${item.id}`"
            :data-conversation-id="item.id"
          >
            <ConversationListItem
              :item="item"
              :display-title="activeTitles.get(item.id)"
              :archive-retry="archiveRetries?.get(item.id)"
              :scope="currentWorkspaceId"
              :selected="selectedConversation === item.id"
              :running="!!conversationRunning?.(item.id)"
              :unread="conversationUnread?.(item.id)"
              @open="emit('conversation', item.id)"
              @open-in-new-tab="emit('conversationInNewTab', item.id)"
              @archive="emit('archive', item.id, $event)"
            />
          </li>
        </ul>
        <p
          v-else-if="!currentWorkspaceId || conversationsLoaded"
          class="empty-conversations"
        >
          {{ t("navigation.noConversationsYet") }}
        </p>
        <SituateButton
          v-if="conversationsHaveMore"
          variant="plain"
          type="button"
          :disabled="conversationsLoading"
          @click="emit('moreConversations', false)"
          >{{ t("navigation.loadMoreConversations") }}</SituateButton
        >
        <SituateDisclosure
          v-if="
            currentWorkspaceId && (conversationsLoaded || conversations?.length)
          "
          :key="currentWorkspaceId"
          class="conversation-archive"
          :label="t('navigation.conversationArchive')"
          :open="archive?.open"
          @update:open="emit('archiveOpen', $event)"
        >
          <SituateLoading
            v-if="
              archive?.loading &&
              !archive.loaded &&
              !archivedConversations.length
            "
            class="conversation-loading"
            placement="inline"
            pending
            :label="t('navigation.loadingConversations')"
          />
          <ul
            v-if="archive?.open && archivedConversations.length"
            :id="archiveListId"
            ref="archiveList"
            class="nav-list"
            :aria-busy="archive?.loading || undefined"
          >
            <li
              v-for="item in archivedConversations"
              :key="item.id"
              :data-conversation-id="item.id"
            >
              <ConversationListItem
                :item="item"
                :display-title="archivedTitles.get(item.id)"
                :archive-retry="archiveRetries?.get(item.id)"
                :scope="currentWorkspaceId"
                :selected="selectedConversation === item.id"
                :running="!!conversationRunning?.(item.id)"
                :unread="conversationUnread?.(item.id)"
                @open="emit('conversation', item.id)"
                @open-in-new-tab="emit('conversationInNewTab', item.id)"
                @archive="emit('archive', item.id, $event)"
              />
            </li>
          </ul>
          <p
            v-else-if="archive?.open && archive.loaded"
            class="empty-conversations"
          >
            {{ t("navigation.noArchivedConversations") }}
          </p>
          <SituateButton
            v-if="archive?.open && archive.hasMore"
            variant="plain"
            type="button"
            class="archive-more"
            :aria-controls="
              archivedConversations.length ? archiveListId : undefined
            "
            :aria-disabled="archive.loading || undefined"
            @click="loadOlderConversations"
            >{{ t("navigation.loadOlderConversations") }}</SituateButton
          >
        </SituateDisclosure>
        <span class="sr-only" role="status">{{ archiveFeedback }}</span>
      </section>
    </div>

    <div
      class="sidebar-footer"
      :class="{ 'has-sync-status': $slots['sync-status'] }"
    >
      <SituateButton
        variant="plain"
        type="button"
        class="footer-action plugins-action"
        :aria-current="pluginsActive ? 'page' : undefined"
        :disabled="!pluginsAvailable"
        :title="
          !pluginsAvailable
            ? t('navigation.pluginsAreUnavailable')
            : shortcut?.('navigation.plugins')
              ? t('navigation.plugins')
              : undefined
        "
        :aria-description="
          pluginsAvailable ? undefined : t('navigation.pluginsAreUnavailable')
        "
        :shortcut="shortcut?.('navigation.plugins')"
        shortcut-placement="tooltip"
        @click="emit('plugins')"
        @mousedown.middle.prevent="emit('viewInNewTab', 'plugins')"
      >
        <SituateIcon name="plugins" /><span>{{ t("navigation.plugins") }}</span>
      </SituateButton>
      <SituateButton
        variant="plain"
        type="button"
        class="footer-action settings-action"
        :aria-current="settingsActive ? 'page' : undefined"
        :disabled="!currentWorkspaceId"
        :title="
          !currentWorkspaceId
            ? t('navigation.settingsAreUnavailable')
            : shortcut?.('navigation.settings')
              ? t('navigation.settings')
              : undefined
        "
        :aria-description="
          !currentWorkspaceId
            ? t('navigation.settingsAreUnavailable')
            : undefined
        "
        :shortcut="shortcut?.('navigation.settings')"
        shortcut-placement="tooltip"
        @click="emit('connect')"
        @mousedown.middle.prevent="emit('viewInNewTab', 'settings')"
      >
        <SituateIcon name="settings" /><span>{{
          t("navigation.settings")
        }}</span>
      </SituateButton>
      <slot name="sync-status" />
    </div>
  </nav>
</template>

<style scoped>
.pinnable-view {
  display: flex;
  align-items: center;
}
.pinnable-view .nav-destination {
  flex: 1;
  min-width: 0;
}
@media (hover: hover) and (pointer: fine) {
  .view-pin {
    opacity: 0;
    pointer-events: none;
  }
  .pinnable-view:hover .view-pin,
  .pinnable-view:has(:focus-visible) .view-pin {
    opacity: 1;
    pointer-events: auto;
  }
}
.view-pin[aria-pressed="true"] {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.view-pin[aria-pressed="true"]:not(:hover) {
  background: transparent;
}
.view-pin[aria-pressed="true"] :deep(svg) {
  fill: currentColor;
}
.footer-action[aria-current="page"] {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  font-weight: 650;
}
.app-sidebar {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  min-width: 0;
  --top-inset: var(--app-safe-area-top, env(safe-area-inset-top, 0px));
  padding: max(
      24px,
      var(--drawer-bar-top, 0px),
      calc(var(--top-inset) - var(--drawer-bar-height, 0px))
    )
    12px
    max(12px, var(--app-safe-area-bottom, env(safe-area-inset-bottom, 0px)));
  background: var(--app-sidebar-surface, var(--app-navigation-surface));
}
.sidebar-brand {
  display: flex;
  min-height: var(--drawer-bar-height, auto);
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-2);
  margin: 0 var(--situate-space-1) var(--situate-space-5);
}
.workspace-menu {
  display: flex;
  align-items: center;
  gap: var(--situate-space-4-5);
  min-width: 0;
  min-height: 44px;
  padding: var(--situate-space-1) var(--situate-space-2);
  border: 0;
  background: transparent;
}
.workspace-picker {
  position: relative;
  min-width: 0;
}
.workspace-context {
  margin: calc(-1 * var(--situate-space-3)) var(--situate-space-3)
    var(--situate-space-5);
}
.workspace-name {
  margin: 0;
  font-size: var(--situate-text-small);
  overflow-wrap: anywhere;
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
}
.workspace-actions {
  width: 280px;
}
.workspace-actions button {
  display: flex;
  align-items: center;
  justify-content: flex-start;
  gap: var(--situate-space-3);
  width: 100%;
  min-height: var(--situate-target-min);
  padding: var(--situate-space-3);
  border: 0;
  border-radius: var(--situate-radius-small);
  background: transparent;
  text-align: left;
  font-size: var(--situate-text-small);
}
.workspace-actions button > span {
  min-width: 0;
  overflow-wrap: anywhere;
}
.workspace-actions small {
  display: block;
  margin-top: var(--situate-space-0-5);
  color: var(--situate-muted);
  font-size: var(--situate-text-label);
}
.workspace-menu-label {
  margin: var(--situate-space-2) var(--situate-space-1) var(--situate-space-1);
  padding: var(--situate-space-4) var(--situate-space-2) var(--situate-space-1);
  border-top: 1px solid var(--situate-line);
  color: var(--situate-muted);
  font-size: var(--situate-text-label);
}
.current-workspace {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.workspace-close {
  margin-top: var(--situate-space-2);
  padding-top: var(--situate-space-2);
  border-top: 1px solid var(--situate-line);
}
.workspace-menu {
  border-radius: var(--situate-radius-small);
}
.workspace-menu[aria-expanded="true"] {
  background: var(--situate-accent-soft, var(--situate-lilac));
}
.workspace-menu[aria-expanded="true"] .situate-icon {
  transform: rotate(180deg);
}
@media (hover: hover) {
  .workspace-menu:hover {
    background: var(--situate-accent-soft, var(--situate-lilac));
  }
  .workspace-actions button:hover {
    background: var(--situate-paper);
  }
}
.workspace-menu img {
  display: block;
  width: 104px;
  height: 32px;
}
.workspace-menu .situate-icon {
  width: 14px;
  height: 14px;
  color: var(--situate-muted);
}
.sidebar-content {
  flex: 1;
  min-height: 0;
  overflow-y: scroll;
  overscroll-behavior: contain;
  padding: 5px;
  margin: -5px;
}
.section-label {
  margin: 0 var(--situate-space-3) var(--situate-space-2);
  color: var(--situate-muted);
  font-size: var(--situate-text-fine);
  font-weight: 700;
  letter-spacing: 0.1em;
  text-transform: uppercase;
}
.nav-list {
  list-style: none;
  margin: 0;
  padding: 0;
}
.nav-destination {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
  width: 100%;
  min-height: var(--situate-row-compact);
  padding: var(--situate-space-3);
  border: 0;
  border-radius: var(--situate-radius-control);
  background: transparent;
  text-align: left;
  font-size: var(--situate-text-small);
  overflow-wrap: anywhere;
}
.nav-destination .situate-icon {
  color: var(--situate-muted);
}
.nav-destination[aria-current="page"] {
  position: relative;
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  font-weight: 600;
}
.nav-destination[aria-current="page"] .situate-icon {
  color: inherit;
}
.nav-destination[aria-current="page"]::before {
  content: "";
  position: absolute;
  left: 0;
  width: 3px;
  height: 20px;
  border-radius: 3px;
  background: var(--situate-accent-strong, var(--situate-violet-deep));
}
.nav-destination:focus:where(html:not([data-input-modality="pointer"]) *) {
  outline: var(--situate-stroke-focus) solid
    var(--situate-accent-strong, var(--situate-cobalt));
  outline-offset: var(--situate-focus-offset);
}
.views-heading {
  min-height: var(--situate-target-min);
  gap: var(--situate-space-1);
}
.more-views.situate-button {
  appearance: none;
  display: inline-flex;
  align-items: center;
  flex-shrink: 0;
  min-height: var(--situate-target-min);
  padding: 0;
  border: 0;
  border-radius: var(--situate-radius-pill);
  background: transparent;
  box-shadow: none;
  color: var(--situate-muted);
  font-family: var(--situate-font-body);
  font-size: var(--situate-text-caption);
  font-weight: var(--situate-weight-emphasis);
  line-height: var(--situate-leading-body);
  -webkit-tap-highlight-color: transparent;
}
.more-views-content {
  display: inline-flex;
  align-items: center;
  gap: var(--situate-space-1-5);
  min-height: 32px;
  padding: var(--situate-space-1) var(--situate-space-2-5)
    var(--situate-space-1) var(--situate-space-3);
  border-radius: inherit;
}
.more-views .situate-icon {
  width: 14px;
  height: 14px;
  transform: rotate(-90deg);
}
.more-views[aria-expanded="true"] .situate-icon {
  transform: rotate(180deg);
}
.more-views:active .more-views-content {
  background: color-mix(in srgb, var(--situate-ink) 8%, transparent);
}
@media (hover: hover) {
  .more-views:hover {
    color: var(--situate-ink);
  }
  .more-views:hover:not(:active) .more-views-content {
    background: color-mix(in srgb, var(--situate-ink) 5%, transparent);
  }
}
.conversations {
  container: conversation-list / inline-size;
  margin-top: var(--situate-space-8);
}
.conversation-archive > :deep(summary) {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  padding-inline: var(--situate-space-3);
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
}
.conversation-archive > :deep(summary .disclosure-chevron) {
  flex: none;
  margin: 0;
}
.conversation-archive .nav-list {
  padding-inline-start: var(--situate-space-3);
}
.archive-more {
  max-inline-size: calc(100% - var(--situate-space-3));
  min-block-size: var(--situate-target-min);
  margin-inline-start: var(--situate-space-3);
  padding: var(--situate-space-2) var(--situate-space-3);
  border: 0;
  border-radius: var(--situate-radius-control);
  background: transparent;
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
  text-align: start;
  text-decoration: underline;
  text-underline-offset: 4px;
  overflow-wrap: anywhere;
}
.archive-more[aria-disabled="true"] {
  cursor: default;
}
.archive-more:active:not([aria-disabled="true"]) {
  color: var(--situate-ink);
}
@media (hover: hover) {
  .archive-more:hover:not([aria-disabled="true"]) {
    color: var(--situate-ink);
  }
}
.section-heading {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.section-heading .section-label {
  margin-bottom: 0;
}
.section-heading .situate-icon-button {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.conversation-loading:not(:empty) {
  margin: var(--situate-space-2) var(--situate-space-3) var(--situate-space-4);
}
.empty-conversations {
  margin: var(--situate-space-2) var(--situate-space-3) var(--situate-space-4);
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
}
.sidebar-footer {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  flex-shrink: 0;
  gap: var(--situate-space-1);
  margin-top: var(--situate-space-5);
  padding-top: var(--situate-space-3);
  border-top: 1px solid var(--situate-line);
}
.sidebar-footer.has-sync-status {
  flex-wrap: nowrap;
  align-items: center;
}
.has-sync-status .footer-action {
  min-inline-size: 0;
  padding-inline: var(--situate-space-1);
  gap: var(--situate-space-1);
}
.has-sync-status .footer-action span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.footer-action {
  display: inline-flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-height: 44px;
  padding: var(--situate-space-2) var(--situate-space-2-5);
  border: 0;
  background: transparent;
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
}
</style>
