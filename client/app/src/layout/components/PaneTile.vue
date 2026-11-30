<script setup lang="ts">
import { computed } from "vue";
import { SituateButton, SituateIcon, SituateIconButton } from "@situate/ui";
import { t } from "@situate/localization";
import PaneHistory from "./PaneHistory.vue";
import type { Pane, TopicTab, LayoutIntent } from "../model";
import { currentEntry, type ViewTarget } from "../navigation";
import type { ShortcutLookup } from "../shortcuts";
import type { PaneEdge } from "../tree";
import { edges, edgeTitle } from "./edges";
const props = defineProps<{
  pane: Pane;
  tab: TopicTab;
  titleFor: (target: ViewTarget) => string;
  active: boolean;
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
const title = computed(() =>
  props.titleFor(currentEntry(props.pane.navigation).target),
);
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
      <SituateButton
        variant="plain"
        class="pane-grip"
        draggable="true"
        :aria-label="t('layoutUi.drag')"
        :title="t('layoutUi.drag')"
        @dragstart="dragStart"
        @dragend="emit('drag', null)"
        aria-haspopup="menu"
        :popovertarget="optionsId"
        @click.prevent="showOptions"
        @keydown.down.exact.prevent="showOptions"
        @keydown.up.exact.prevent="showOptions"
      >
        <SituateIcon name="grip" />
      </SituateButton>
      <PaneHistory
        :pane="pane"
        :shortcut="active ? shortcut : undefined"
        @navigate="
          emit('intent', {
            type: 'history',
            tabId: tab.id,
            paneId: pane.id,
            delta: $event,
          })
        "
      />
      <SituateButton
        variant="plain"
        class="pane-title"
        :title="t('layoutUi.title', { title })"
        aria-haspopup="menu"
        :popovertarget="optionsId"
        @click.prevent="showOptions"
        @keydown.down.exact.prevent="showOptions"
        @keydown.up.exact.prevent="showOptions"
      >
        <span data-localization-content="user">{{ title }}</span>
      </SituateButton>
      <SituateIconButton
        icon="more"
        :label="t('layoutUi.namedPaneOptions', { title })"
        aria-haspopup="menu"
        :aria-expanded="optionsOpen"
        :popovertarget="optionsId"
        @click.prevent="showOptions"
        @keydown.down.exact.prevent="showOptions"
        @keydown.up.exact.prevent="showOptions"
      />
      <SituateIconButton
        icon="close"
        :label="t('layoutUi.closePane')"
        :shortcut="active ? shortcut?.('layout.close-only-pane') : undefined"
        @click="
          emit('intent', { type: 'close-pane', tabId: tab.id, paneId: pane.id })
        "
      />
    </header>
    <div class="pane-body">
      <div :key="currentEntry(pane.navigation).id" class="pane-view">
        <slot name="pane" :pane="pane" :tab="tab" :active="active" />
      </div>
    </div>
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
  --pane-control-size: 36px;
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
.pane-toolbar :deep(.situate-icon-button),
.pane-grip {
  width: var(--pane-control-size);
  height: var(--pane-control-size);
  flex: 0 0 var(--pane-control-size);
  padding: var(--situate-space-2);
  border-radius: var(--situate-radius-small);
}
.pane-grip {
  display: grid;
  place-items: center;
  border: 0;
  background: transparent;
  color: var(--situate-muted);
  cursor: grab;
}
.pane-title {
  display: flex;
  gap: var(--situate-space-2);
  align-items: center;
  flex: 1;
  min-width: 0;
  height: var(--pane-control-size);
  padding: 0 var(--situate-space-1-5);
  border: 0;
  background: transparent;
  text-align: start;
  font-size: var(--situate-text-caption);
  font-weight: 600;
}
.pane-title span {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.pane-title svg {
  width: 16px;
  height: 16px;
  flex-shrink: 0;
  color: var(--situate-muted);
}
.pane-view {
  height: 100%;
  min-height: 0;
  min-width: 0;
}
.pane-body {
  position: relative;
  flex: 1;
  min-height: 0;
  container: pane / inline-size;
}
.drop-targets {
  position: absolute;
  inset: 48px 4px 4px;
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
@media (pointer: coarse) {
  .pane-toolbar {
    --pane-control-size: var(--situate-target-min);
  }
}
</style>
