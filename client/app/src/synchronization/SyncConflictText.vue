<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  useTemplateRef,
} from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateIconButton } from "@situate/ui";
import { compareConflictText } from "./conflict-comparison";

const props = defineProps<{ local: string; incoming: string }>();
const parts = computed(() => compareConflictText(props.local, props.incoming));
const changes = computed(() =>
  parts.value.filter(({ lines }) => lines[0]?.changed),
);
const expanded = ref(new Set<number>());
const current = ref(0);
const view = useTemplateRef<HTMLElement>("view");
const header = useTemplateRef<HTMLElement>("header");
const table = useTemplateRef<HTMLElement>("table");
const scrollable = ref(false);
let resize: ResizeObserver | undefined;

onMounted(() => {
  const scroll = view.value;
  if (!scroll || !table.value) return;
  resize = new ResizeObserver(() => {
    scrollable.value =
      scroll.scrollHeight > scroll.clientHeight ||
      scroll.scrollWidth > scroll.clientWidth;
  });
  resize.observe(scroll);
  resize.observe(table.value);
});
onBeforeUnmount(() => resize?.disconnect());

const sides = ["local", "incoming"] as const;
let jumpedTo: number | undefined;

function rowAt(start: number) {
  return view.value?.querySelector<HTMLElement>(`[data-line="${start}"]`);
}
function top() {
  return header.value?.getBoundingClientRect().bottom ?? 0;
}
function align(row: HTMLElement, offset = 0) {
  if (!view.value) return;
  view.value.scrollTop += row.getBoundingClientRect().top - top() - offset;
  jumpedTo = view.value.scrollTop;
}
function jump(index: number) {
  const part = changes.value[index];
  const row = part && rowAt(part.start);
  if (!row) return;
  current.value = index;
  align(row);
}
onMounted(async () => {
  await nextTick();
  const first = changes.value[0];
  const row = first && rowAt(first.start);
  if (
    row &&
    view.value &&
    row.getBoundingClientRect().top >= view.value.getBoundingClientRect().bottom
  )
    jump(0);
});
function trackChange() {
  const scroll = view.value;
  if (!scroll || scroll.scrollTop === jumpedTo) return;
  jumpedTo = undefined;
  let index = 0;
  const atEnd =
    scroll.scrollTop + scroll.clientHeight >= scroll.scrollHeight - 1;
  const position =
    atEnd && scroll.scrollTop > 0
      ? scroll.getBoundingClientRect().bottom
      : top() + 1;
  for (const [next, part] of changes.value.entries()) {
    if ((rowAt(part.start)?.getBoundingClientRect().top ?? Infinity) > position)
      break;
    index = next;
  }
  current.value = index;
}
function toggleFold(start: number) {
  if (expanded.value.has(start)) expanded.value.delete(start);
  else expanded.value.add(start);
}
function preservePosition() {
  const row = Array.from(
    view.value?.querySelectorAll<HTMLElement>("tbody tr") ?? [],
  ).find((candidate) => candidate.getBoundingClientRect().bottom > top());
  const offset = (row?.getBoundingClientRect().top ?? top()) - top();
  return () => {
    if (row) align(row, offset);
  };
}
defineExpose({ preservePosition });
</script>

<template>
  <div
    v-if="changes.length > 1"
    class="change-navigation"
    role="group"
    :aria-label="t('syncConflict.changeNavigation')"
  >
    <SituateIconButton
      icon="back"
      :label="t('syncConflict.previousChange')"
      :disabled="current === 0"
      @click="jump(current - 1)"
    />
    <span role="status">{{
      t("syncConflict.changePosition", {
        current: current + 1,
        total: changes.length,
      })
    }}</span>
    <SituateIconButton
      icon="forward"
      :label="t('syncConflict.nextChange')"
      :disabled="current === changes.length - 1"
      @click="jump(current + 1)"
    />
  </div>
  <div
    ref="view"
    class="comparison-scroll"
    :tabindex="scrollable ? 0 : undefined"
    role="region"
    :aria-label="t('syncConflict.compare')"
    @scroll="trackChange"
  >
    <table
      ref="table"
      class="comparison-table"
      data-dialog-document
      :aria-label="t('syncConflict.compare')"
    >
      <thead ref="header">
        <tr>
          <th scope="col">{{ t("syncConflict.local") }}</th>
          <th scope="col">{{ t("syncConflict.incoming") }}</th>
        </tr>
      </thead>
      <tbody>
        <template v-for="part in parts" :key="part.start">
          <tr v-if="part.fold">
            <td colspan="2" class="fold">
              <SituateButton
                size="small"
                variant="plain"
                :aria-expanded="expanded.has(part.start)"
                @click="toggleFold(part.start)"
              >
                {{
                  expanded.has(part.start)
                    ? t("syncConflict.hideLines", { count: part.lines.length })
                    : t("syncConflict.showLines", { count: part.lines.length })
                }}
              </SituateButton>
            </td>
          </tr>
          <template v-if="!part.fold || expanded.has(part.start)">
            <tr
              v-for="(line, index) in part.lines"
              :key="index"
              :data-line="part.start + index"
              :class="{ changed: line.changed }"
            >
              <td v-for="side in sides" :key="side">
                <template v-if="line[side]">
                  <span class="line-number" aria-hidden="true">{{
                    side === "local" ? line[side]?.before : line[side]?.after
                  }}</span>
                  <span class="line-text"
                    >{{ line[side]?.text
                    }}<small v-if="line[side]?.noNewline">{{
                      t("syncConflict.noNewline")
                    }}</small></span
                  >
                </template>
              </td>
            </tr>
          </template>
        </template>
      </tbody>
    </table>
  </div>
</template>

<style scoped>
.change-navigation {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: var(--situate-space-2);
}
.comparison-scroll {
  max-block-size: min(52dvh, 38rem);
  overflow: auto;
  overscroll-behavior: contain;
  border: var(--situate-stroke-divider) solid var(--situate-control-line);
  border-radius: var(--situate-radius-control);
}
.comparison-table {
  inline-size: 100%;
  table-layout: fixed;
  border-spacing: 0;
  font-size: var(--situate-text-small);
}
th {
  position: sticky;
  inset-block-start: 0;
  z-index: 1;
  padding: var(--situate-space-2);
  background: var(--situate-surface);
  text-align: start;
}
th + th,
td + td {
  border-inline-start: var(--situate-stroke-divider) solid
    var(--situate-control-line);
}
td {
  padding-inline: var(--situate-space-2);
  vertical-align: top;
}
.changed td {
  background: color-mix(in srgb, var(--situate-ink) 8%, var(--situate-surface));
}
.line-number {
  display: inline-block;
  inline-size: 3ch;
  margin-inline-end: var(--situate-space-2);
  color: var(--situate-muted);
  user-select: none;
}
.line-text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font-family: var(--situate-font-mono);
}
.line-text small {
  margin-inline-start: var(--situate-space-2);
  color: var(--situate-muted);
  font-family: var(--situate-font-body);
}
.fold {
  text-align: center;
}
</style>
