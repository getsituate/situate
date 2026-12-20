<script setup lang="ts">
import { computed, onMounted, ref, useId, useTemplateRef } from "vue";
import { SituateIconButton, SituateRadio } from "../ui";
import { vOverflowTabStop } from "../ui/overflow-tab-stop";
import copy from "../localization/en.synchronization.json";
import { compareConflictText } from "./conflict-comparison";
import type {
  SyncConflict,
  SyncConflictChoice,
  SyncConflictSide,
} from "./conflicts";

const props = defineProps<{ conflict: SyncConflict; group: string }>();
const choice = defineModel<SyncConflictChoice | "">({ required: true });
const sides = [
  {
    id: "local",
    label: copy.conflictThisDevice,
    choiceLabel: copy.conflictKeepLocal,
  },
  {
    id: "remote",
    label: copy.conflictOtherDevice,
    choiceLabel: copy.conflictKeepRemote,
  },
] as const;
const comparison = computed(() => compareConflictText(props.conflict.versions));
const hunks = computed(() =>
  comparison.value.parts.filter(({ lines }) => lines[0]?.changed),
);
const expanded = ref(new Set<number>());
const current = ref(0);
const view = useTemplateRef<HTMLElement>("view");
const header = useTemplateRef<HTMLElement>("header");
const foldId = useId();
let jumpScrollTop: number | undefined;

function contentTop() {
  return header.value?.getBoundingClientRect().bottom ?? 0;
}
function changeRow(index: number) {
  const start = hunks.value[index]?.start;
  return start === undefined
    ? null
    : view.value?.querySelector<HTMLElement>(`[data-line="${start}"]`);
}
function scrollToTopOf(row: HTMLElement, offset = 0) {
  if (!view.value) return;
  view.value.scrollTop +=
    row.getBoundingClientRect().top - contentTop() - offset;
  jumpScrollTop = view.value.scrollTop;
}
function jump(index: number) {
  const row = changeRow(index);
  if (!row) return;
  current.value = index;
  scrollToTopOf(row);
}
function updateCurrent() {
  const scroll = view.value;
  if (!scroll || scroll.scrollTop === jumpScrollTop) return;
  jumpScrollTop = undefined;
  const top = contentTop();
  const bottom = scroll.getBoundingClientRect().bottom;
  const atEnd =
    scroll.scrollTop > 0 &&
    scroll.scrollHeight - scroll.clientHeight - scroll.scrollTop < 1;
  const readingLine = atEnd ? bottom : top + Math.min(24, (bottom - top) / 3);
  let index = 0;
  for (let next = 1; next < hunks.value.length; next++) {
    if (
      (changeRow(next)?.getBoundingClientRect().top ?? Infinity) > readingLine
    )
      break;
    index = next;
  }
  current.value = index;
}
onMounted(() => {
  const first = changeRow(0);
  if (
    first &&
    view.value &&
    first.getBoundingClientRect().bottom >
      view.value.getBoundingClientRect().bottom
  )
    jump(0);
});
function preservePosition() {
  const top = contentTop();
  const anchor = [
    ...(view.value?.querySelectorAll<HTMLElement>("tbody tr") ?? []),
  ].find((row) => row.getBoundingClientRect().bottom > top + 1);
  const offset = (anchor?.getBoundingClientRect().top ?? top) - top;
  return () => {
    if (anchor) scrollToTopOf(anchor, offset);
  };
}
defineExpose({ preservePosition });

function toggleFold(start: number) {
  if (expanded.value.has(start)) expanded.value.delete(start);
  else expanded.value.add(start);
}
function foldLabel(start: number, count: number) {
  return (
    expanded.value.has(start) ? copy.conflictHideLines : copy.conflictShowLines
  ).replace("{count}", String(count));
}
function select(side: SyncConflictSide) {
  if (window.getSelection()?.type !== "Range") choice.value = side;
}
</script>

<template>
  <div class="comparison">
    <div class="comparison-toolbar">
      <p data-dialog-help>{{ conflict.context }}</p>
      <div
        v-if="hunks.length > 1"
        class="change-navigation"
        role="group"
        :aria-label="copy.conflictChangeNavigation"
      >
        <SituateIconButton
          icon="chevron"
          :label="copy.conflictPreviousChange"
          :aria-disabled="current === 0"
          class="previous-change"
          @click="jump(current - 1)"
        />
        <span role="status">{{
          copy.conflictChangePosition
            .replace("{current}", String(current + 1))
            .replace("{total}", String(hunks.length))
        }}</span>
        <SituateIconButton
          icon="chevron"
          :label="copy.conflictNextChange"
          :aria-disabled="current === hunks.length - 1"
          @click="jump(current + 1)"
        />
      </div>
    </div>
    <div
      ref="view"
      v-overflow-tab-stop
      class="comparison-scroll"
      role="region"
      :aria-label="copy.compareVersions"
      @scroll="updateCurrent"
    >
      <table
        class="comparison-table"
        data-dialog-document
        :aria-label="copy.compareVersions"
      >
        <thead ref="header">
          <tr>
            <th
              v-for="side in sides"
              :key="side.id"
              scope="col"
              :class="{ 'selected-version': choice === side.id }"
            >
              <label :for="`${group}-${side.id}`">
                <SituateRadio
                  :id="`${group}-${side.id}`"
                  v-model="choice"
                  :name="group"
                  :value="side.id"
                  :aria-label="side.choiceLabel"
                  required
                />
                <strong>{{ side.label }}</strong>
              </label>
            </th>
          </tr>
        </thead>
        <template v-for="part in comparison.parts" :key="part.start">
          <tbody v-if="part.fold">
            <tr class="fold-row">
              <td colspan="2">
                <SituateIconButton
                  variant="plain"
                  class="fold-control"
                  :icon="expanded.has(part.start) ? undefined : 'more'"
                  :label="foldLabel(part.start, part.lines.length)"
                  :aria-expanded="expanded.has(part.start)"
                  :aria-controls="`${foldId}-${part.start}`"
                  @click="toggleFold(part.start)"
                  ><span v-if="expanded.has(part.start)" aria-hidden="true"
                    >−</span
                  ></SituateIconButton
                >
              </td>
            </tr>
          </tbody>
          <tbody :id="part.fold ? `${foldId}-${part.start}` : undefined">
            <template v-if="!part.fold || expanded.has(part.start)">
              <tr
                v-for="(line, index) in part.lines"
                :key="index"
                :data-line="part.start + index"
                :class="{
                  'changed-line': line.changed,
                  'current-change':
                    line.changed && hunks[current]?.start === part.start,
                }"
              >
                <td
                  v-for="side in sides"
                  :key="side.id"
                  :data-side="side.id"
                  @click="select(side.id)"
                >
                  <template v-if="line[side.id] !== undefined">{{
                    line[side.id] || " "
                  }}</template>
                  <template v-else>
                    <span aria-hidden="true">—</span>
                    <span class="sr-only">{{ copy.conflictMissingLine }}</span>
                  </template>
                </td>
              </tr>
            </template>
          </tbody>
        </template>
      </table>
    </div>
  </div>
</template>

<style scoped>
.comparison {
  display: flex;
  flex-direction: column;
  min-block-size: 0;
  gap: var(--situate-space-2);
}
.comparison-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 0 var(--situate-space-2);
}
.comparison-toolbar > p {
  margin: 0;
}
.change-navigation {
  display: flex;
  align-items: center;
  font-size: var(--situate-text-small);
  font-variant-numeric: tabular-nums;
  margin-inline-start: auto;
}
.change-navigation button[aria-disabled="true"] {
  opacity: 0.45;
  cursor: default;
}
.previous-change :deep(svg) {
  rotate: 180deg;
}
.comparison-scroll {
  min-block-size: 0;
  overflow: auto;
  overscroll-behavior: contain;
  scroll-padding-block-start: var(--situate-target-min);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
}
.comparison-scroll:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
.comparison-table {
  inline-size: 100%;
  table-layout: fixed;
  border-spacing: 0;
  text-align: start;
}
.comparison-table thead {
  position: sticky;
  inset-block-start: 0;
  z-index: 1;
  background: var(--situate-paper);
}
.comparison-table th {
  padding: 0;
  border-block-end: 1px solid var(--situate-line);
}
.comparison-table th + th,
.comparison-table td + td {
  border-inline-start: 1px solid var(--situate-line);
}
.comparison-table th.selected-version {
  background: var(--situate-lilac);
  box-shadow: inset 0 -2px
    var(--situate-accent-strong, var(--situate-violet-deep));
}
.comparison-table label {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-block-size: var(--situate-target-min);
  padding-inline: var(--situate-space-3);
  font-size: var(--situate-text-small);
  cursor: pointer;
}
.comparison-table :deep(input) {
  flex: none;
  margin: 0;
}
.comparison-table td[data-side] {
  padding: 0 var(--situate-space-3);
  vertical-align: top;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font: var(--situate-text-caption) / 1.65 var(--situate-font-mono);
  cursor: pointer;
}
.changed-line {
  background: var(--situate-lilac);
}
.changed-line td {
  box-shadow: inset 2px 0 var(--situate-muted);
}
.current-change td {
  box-shadow: inset 2px 0
    var(--situate-accent-strong, var(--situate-violet-deep));
}
.fold-row td {
  padding: 0;
}
.fold-control {
  display: grid;
  place-items: center;
  inline-size: 100%;
  min-block-size: 26px;
  padding: 0;
  border: 0;
  border-block: 1px solid var(--situate-line);
  border-radius: 0;
  background: color-mix(in srgb, var(--situate-paper) 94%, var(--situate-ink));
  color: var(--situate-muted);
  font: inherit;
  cursor: pointer;
}
.fold-control :deep(svg) {
  inline-size: 18px;
  block-size: 18px;
}
.fold-control:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: -3px;
}
@media (hover: hover) {
  .fold-control:hover {
    background: var(--situate-lilac);
    color: var(--situate-ink);
  }
}
@media (pointer: coarse) {
  .fold-control {
    min-block-size: var(--situate-target-min);
  }
}
@media (forced-colors: active) {
  .comparison-table th.selected-version {
    border-block-end: 2px solid Highlight;
  }
  .changed-line td[data-side] {
    border-block-start: 1px solid GrayText;
  }
  .current-change td[data-side] {
    border-block-start-color: Highlight;
  }
}
</style>
