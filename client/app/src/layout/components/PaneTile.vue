<script setup lang="ts">
import { computed, provide, shallowRef, watch } from "vue";
import { SituateIcon, SituateTooltip } from "@situate/ui";
import { t } from "@situate/localization";
import { invoke } from "@tauri-apps/api/core";
import ErrorDialog from "../../errors/ErrorDialog.vue";
import PaneControls from "./PaneControls.vue";
import type { Pane, TopicTab, LayoutIntent } from "../model";
import { currentEntry, type ViewTarget } from "../navigation";
import type { ShortcutLookup } from "../shortcuts";
import type { PaneEdge } from "../tree";
import { edges, edgeTitle } from "./edges";
import { paneVisibility } from "../pane-visibility";
const props = defineProps<{
  pane: Pane;
  tab: TopicTab;
  titleFor: (target: ViewTarget) => string;
  active: boolean;
  visible: boolean;
  dragging: string | null;
  maximized: boolean;
  compact?: boolean;
  optionsId?: string;
  optionsOpen?: boolean;
  shortcut?: ShortcutLookup;
}>();
defineSlots<{
  pane(props: { pane: Pane; tab: TopicTab; active: boolean }): unknown;
}>();
const emit = defineEmits<{
  intent: [intent: LayoutIntent];
  options: [id: string, event: Event];
  drag: [id: string | null];
}>();
function showOptions(event: Event) {
  emit("options", props.pane.id, event);
}
const entry = computed(() => currentEntry(props.pane.navigation));
const viewKey = computed(() => {
  const { target, id } = entry.value;
  // Settings keeps unfinished connection forms while switching categories.
  return target.kind === "view" && target.viewId === "settings"
    ? "settings"
    : `entry:${id}`;
});
const visible = computed(() => props.visible);
provide(paneVisibility, visible);
const mountedViewKey = shallowRef<string>();
watch(
  [viewKey, visible],
  ([key, shown]) => {
    if (shown) mountedViewKey.value = key;
    else if (mountedViewKey.value !== key) mountedViewKey.value = undefined;
  },
  { immediate: true },
);
const title = computed(() => props.titleFor(entry.value.target));
const pluginView = computed(() => {
  const { target } = entry.value;
  return target.kind === "view" && target.viewId.includes(":");
});
const linkError = shallowRef(false);
async function followPluginLink(event: MouseEvent) {
  if (!pluginView.value || event.defaultPrevented || event.button > 1) return;
  const href =
    event.target instanceof Element
      ? event.target.closest("a[href]")?.getAttribute("href")?.trim()
      : undefined;
  if (!href || !/^[a-z][a-z0-9+.-]*:/i.test(href)) return;
  event.preventDefault();
  try {
    await invoke("open_plugin_link", { href });
  } catch {
    linkError.value = true;
  }
}
function dragStart(event: DragEvent) {
  event.dataTransfer?.setData("application/x-situate-pane", props.pane.id);
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
  emit("drag", props.pane.id);
}
function drop(edge: PaneEdge) {
  if (props.dragging)
    emit("intent", {
      type: "move",
      tabId: props.tab.id,
      paneId: props.dragging,
      targetPaneId: props.pane.id,
      edge,
    });
  emit("drag", null);
}
function activate() {
  if (!props.active)
    emit("intent", {
      type: "select-pane",
      tabId: props.tab.id,
      paneId: props.pane.id,
    });
}
</script>

<template>
  <section
    class="pane-tile"
    :class="{ active, compact }"
    :data-pane="pane.id"
    :aria-label="t('layoutUi.namedPane', { title })"
    @focusin="activate"
    @pointerdown="$event.button < 3 && activate()"
  >
    <header v-if="!compact" class="pane-toolbar">
      <span
        class="pane-grip"
        draggable="true"
        aria-hidden="true"
        :title="t('layoutUi.drag')"
        @dragstart="dragStart"
        @dragend="emit('drag', null)"
      >
        <SituateIcon name="grip" />
      </span>
      <SituateTooltip
        v-slot="{ triggerAttrs }"
        :text="t('layoutUi.title', { title })"
      >
        <div class="pane-title" tabindex="-1" v-bind="triggerAttrs">
          <span data-localization-content="user">{{ title }}</span>
        </div>
      </SituateTooltip>
      <PaneControls
        :pane="pane"
        :title="title"
        :shortcut="active ? shortcut : undefined"
        :options-id="optionsId"
        :options-open="optionsOpen"
        closable
        @options="showOptions"
        @close="
          emit('intent', { type: 'close-pane', tabId: tab.id, paneId: pane.id })
        "
        @history="
          emit('intent', {
            type: 'history',
            tabId: tab.id,
            paneId: pane.id,
            delta: $event,
          })
        "
      />
    </header>
    <div class="pane-body">
      <div
        v-if="mountedViewKey === viewKey"
        :key="viewKey"
        class="pane-view"
        :class="{ 'plugin-view-scroll': pluginView }"
        :role="pluginView ? 'group' : undefined"
        :aria-label="pluginView ? t('layoutUi.title', { title }) : undefined"
        :tabindex="pluginView ? 0 : undefined"
        @click="followPluginLink"
        @auxclick="followPluginLink"
      >
        <slot name="pane" :pane="pane" :tab="tab" :active="active" />
      </div>
    </div>
    <ErrorDialog
      v-if="linkError"
      :open="linkError"
      :message="t('native.files.external.openFailed')"
      @dismiss="linkError = false"
    />
    <div
      v-if="dragging && dragging !== pane.id && !maximized"
      class="drop-targets"
      aria-hidden="true"
    >
      <div
        v-for="edge in edges"
        :key="edge"
        :class="`drop-${edge}`"
        @dragover.prevent
        @drop.prevent.stop="drop(edge)"
      >
        {{ edgeTitle(edge) }}
      </div>
    </div>
  </section>
</template>

<style scoped>
.pane-tile {
  height: 100%;
  min-width: 0;
  min-height: 0;
  position: relative;
  display: flex;
  flex-direction: column;
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-surface);
}
.pane-tile:not(.compact) {
  overflow: clip;
}
.pane-tile.active {
  border-color: var(--situate-accent-strong, var(--situate-violet-deep));
}
/* Paint above child backgrounds without extending beyond the pane. */
.pane-tile.active:not(.compact)::after {
  content: "";
  position: absolute;
  inset: 0;
  z-index: 1;
  border: 1px solid var(--situate-accent-strong, var(--situate-violet-deep));
  border-radius: 11px;
  pointer-events: none;
}
.pane-tile.compact {
  border: 0;
  border-radius: 0;
  box-shadow: none;
}
.pane-toolbar {
  display: flex;
  gap: 0;
  flex: 0 0 auto;
  align-items: center;
  padding: var(--situate-space-1) var(--situate-space-2);
  border-bottom: 1px solid var(--situate-line);
  border-radius: 11px 11px 0 0;
  background: var(--app-themed-paper, var(--situate-surface));
}
.active .pane-toolbar {
  background: color-mix(
    in srgb,
    var(--situate-accent-soft, var(--situate-lilac)) 60%,
    var(--situate-surface)
  );
}
.pane-grip {
  display: grid;
  place-items: center;
  width: 26px;
  height: var(--situate-target-min);
  flex: 0 0 26px;
  color: var(--situate-muted);
  cursor: grab;
}
.pane-title {
  display: flex;
  gap: var(--situate-space-2);
  align-items: center;
  flex: 1;
  min-width: 0;
  height: var(--situate-target-min);
  padding: 0 var(--situate-space-1-5);
  text-align: start;
  font-size: var(--situate-text-caption);
  font-weight: 600;
}
.pane-title span {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.pane-title:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
.pane-view {
  height: 100%;
  min-height: 0;
  min-width: 0;
}
.plugin-view-scroll {
  overflow: auto;
}
.pane-body {
  position: relative;
  flex: 1;
  min-height: 0;
  container: pane / inline-size;
}
.drop-targets {
  position: absolute;
  inset: calc(var(--situate-target-min) + 9px) 4px 4px;
  display: grid;
  grid-template-columns: 1fr 1.5fr 1fr;
  grid-template-rows: 1fr 1fr 1fr;
  gap: var(--situate-space-1);
  padding: var(--situate-space-2);
  background: color-mix(in srgb, var(--situate-surface) 92%, transparent);
}
.drop-targets div {
  display: grid;
  place-items: center;
  border: 2px dashed var(--situate-accent-strong, var(--situate-violet-deep));
  border-radius: var(--situate-radius-small);
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  background: var(--situate-accent-soft, var(--situate-lilac));
  font-size: var(--situate-text-small);
}
.drop-left {
  grid-area: 2 / 1;
}
.drop-right {
  grid-area: 2 / 3;
}
.drop-top {
  grid-area: 1 / 2;
}
.drop-bottom {
  grid-area: 3 / 2;
}
.drop-targets div:hover {
  background: var(--situate-accent-strong, var(--situate-violet-deep));
  color: var(--situate-surface);
}
</style>
