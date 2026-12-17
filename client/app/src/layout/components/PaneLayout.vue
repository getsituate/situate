<script setup lang="ts">
import {
  computed,
  onBeforeUnmount,
  onMounted,
  reactive,
  ref,
  shallowRef,
  useId,
  watch,
} from "vue";
import { SituateResizeHandle } from "@situate/ui";
import { t } from "@situate/localization";
import PaneTile from "./PaneTile.vue";
import {
  dimensions,
  projectLayout,
  type LayoutBox,
  type FixedSplit,
} from "./geometry";
import type { ShortcutLookup } from "../shortcuts";
import { paneOrder } from "../tree";
import type { LayoutIntent, Pane, TopicTab } from "../model";
import type { ViewTarget } from "../navigation";

const props = defineProps<{
  tab: TopicTab;
  visible: boolean;
  single: boolean;
  fixedSplit?: FixedSplit;
  focusedPaneId?: string;
  titleFor: (target: ViewTarget) => string;
  dragging: string | null;
  optionsId: string;
  optionsPaneId?: string;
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
const instanceId = useId();
const canvas = ref<HTMLElement>();
const size = ref({ width: 0, height: 0 });
let observer: ResizeObserver | undefined;
onMounted(() => {
  observer = new ResizeObserver(([entry]) => {
    if (entry && props.visible) {
      const { width, height } = entry.contentRect;
      size.value = { width, height };
    }
  });
  if (canvas.value) observer.observe(canvas.value);
});
onBeforeUnmount(() => observer?.disconnect());

const paneIds = computed(() => paneOrder(props.tab.layout));
const mountedPanes = shallowRef(new Set<string>());
function shown(id: string) {
  return !props.single || props.focusedPaneId === id;
}
watch(
  [paneIds, () => props.visible, () => props.single, () => props.focusedPaneId],
  ([ids, visible]) => {
    mountedPanes.value = new Set(
      ids.filter((id) => (visible && shown(id)) || mountedPanes.value.has(id)),
    );
  },
  { immediate: true },
);
const minimum = computed(() => dimensions(props.tab.layout));
const preview = reactive(new Map<string, number>());
watch([() => props.tab.layout, () => props.single], () => preview.clear());
// Panes stay siblings even when their branches in the split tree change.
const placements = computed(() =>
  projectLayout(
    props.tab.layout,
    size.value,
    minimum.value,
    preview,
    props.fixedSplit,
  ),
);
const paneDomId = (id: string) => `${instanceId}-pane-${id}`;
function position({ x, y, width, height }: LayoutBox) {
  return {
    insetInlineStart: `${x}px`,
    insetBlockStart: `${y}px`,
    width: `${width}px`,
    height: `${height}px`,
  };
}
function resize(splitId: string, ratio: number) {
  emit("intent", { type: "resize", tabId: props.tab.id, splitId, ratio });
  preview.delete(splitId);
}
</script>

<template>
  <div
    ref="canvas"
    class="layout-canvas"
    :class="{ single }"
    :style="
      single
        ? undefined
        : {
            minWidth: `${minimum.width}px`,
            minHeight: `${minimum.height}px`,
          }
    "
  >
    <template v-for="item in placements" :key="`${item.kind}:${item.id}`">
      <PaneTile
        v-if="item.kind === 'pane' && mountedPanes.has(item.id)"
        v-show="shown(item.id)"
        :id="paneDomId(item.id)"
        :style="single ? undefined : position(item.box)"
        :pane="tab.panes.find((pane) => pane.id === item.id)!"
        :tab="tab"
        :title-for="titleFor"
        :visible="visible && shown(item.id)"
        :active="
          visible && (single ? focusedPaneId : tab.activePaneId) === item.id
        "
        :compact="single"
        :dragging="single ? null : dragging"
        :maximized="single"
        :options-id="optionsId"
        :options-open="optionsPaneId === item.id"
        :shortcut="shortcut"
        @intent="emit('intent', $event)"
        @options="(id, event) => emit('options', id, event)"
        @drag="emit('drag', $event)"
      >
        <template #pane="slotProps"
          ><slot name="pane" v-bind="slotProps"
        /></template>
      </PaneTile>
      <div
        v-else-if="item.kind === 'divider' && !single"
        class="layout-divider"
        :style="position(item.box)"
      >
        <SituateResizeHandle
          :model-value="item.value"
          :min="item.min"
          :max="item.max"
          :reset-value="item.total / 2"
          :label="t('layoutUi.resize')"
          :controls="paneOrder(item.first).map(paneDomId).join(' ')"
          :orientation="item.axis === 'row' ? 'vertical' : 'horizontal'"
          @update:model-value="preview.set(item.id, $event / item.total)"
          @change="
            resize(
              item.id,
              Math.max(item.min, Math.min(item.max, $event)) / item.total,
            )
          "
          @dragging="(active) => !active && preview.delete(item.id)"
        />
      </div>
    </template>
  </div>
</template>

<style scoped>
.layout-canvas {
  position: relative;
  height: 100%;
}
.layout-canvas > .pane-tile,
.layout-divider {
  position: absolute;
}
.single > .pane-tile {
  inset: 0;
}
.layout-divider {
  display: grid;
  grid-template: minmax(0, 1fr) / minmax(0, 1fr);
  place-items: center;
  pointer-events: none;
}
.layout-divider > .situate-resize-handle {
  position: relative;
  inset: auto;
  pointer-events: auto;
}
.layout-divider > .vertical {
  height: 100%;
}
.layout-divider > .horizontal {
  width: 100%;
}
</style>
