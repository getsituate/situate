<script setup lang="ts">
import { computed, ref, useId } from "vue";
import { SituateButton, SituatePopover } from "@situate/ui";
import { t } from "@situate/localization";
import type { Status } from "../../ai/api";
import type { ChatState } from "../../ai/chat";
import { useModelCatalog } from "../../ai/useModelCatalog";
import { contextThreshold } from "../../ai/compaction-runtime";

const props = defineProps<{
  status: Status;
  reading?: ChatState["contextUsage"];
  running?: boolean;
}>();
const reading = computed(() => props.reading?.());
const selected = computed(() =>
  props.status.catalog?.selectable?.find(
    (model) => model.id === props.status.selectedModel,
  ),
);
const { catalog } = useModelCatalog(
  () => !!props.status.config && !selected.value,
);
const limits = computed(() => {
  const request = reading.value?.estimate;
  if (props.running && request) return request;
  const { config, selectedModel } = props.status;
  let model = selected.value;
  if (!model && config && selectedModel && catalog.value) {
    try {
      model = catalog.value.connectionModel(config, selectedModel);
    } catch {
      return undefined;
    }
  }
  if (!model) return request;
  return {
    window: model.contextWindow,
    threshold: contextThreshold(model.contextWindow, model.maxTokens),
  };
});
const used = computed(() => (reading.value ? reading.value.used : 0));
const percent = computed(() =>
  limits.value && used.value !== undefined
    ? Math.min(100, (100 * used.value) / limits.value.threshold)
    : undefined,
);
const label = computed(() => {
  const amount = percent.value;
  if (amount === undefined) return t("chat.contextUnknown");
  const value =
    amount > 0 && amount < 1
      ? t("chat.contextBelowOne")
      : t("chat.contextPercent", { percent: Math.floor(amount) });
  return t("chat.contextLabel", { value });
});
const detail = computed(() => {
  if (!limits.value) return t("chat.contextUnknown");
  const { window, threshold } = limits.value;
  return used.value === undefined
    ? t("chat.contextLimits", { window, threshold })
    : `${label.value}\n${t("chat.contextDetails", { window, threshold, used: used.value })}`;
});
const id = useId();
const control = ref<InstanceType<typeof SituateButton>>();
const open = ref(false);
</script>
<template>
  <SituateButton
    ref="control"
    class="context-meter"
    variant="plain"
    :aria-label="label"
    :title="open ? undefined : detail"
    :aria-expanded="open"
    :aria-controls="id"
    aria-haspopup="dialog"
    :popovertarget="id"
    @click.prevent="open = !open"
  >
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <circle
        cx="10"
        cy="10"
        r="8"
        opacity=".3"
        :stroke-dasharray="percent === undefined ? '3 2' : undefined"
      />
      <circle
        v-if="percent"
        cx="10"
        cy="10"
        r="8"
        pathLength="100"
        :stroke-dasharray="`${percent} 100`"
        transform="rotate(-90 10 10)"
      />
    </svg>
  </SituateButton>
  <SituatePopover
    :id="id"
    :open="open"
    :anchor="control?.element"
    :label="label"
    align="end"
    static-surface
    @close="open = false"
  >
    <p class="context-detail">{{ detail }}</p>
  </SituatePopover>
</template>
<style scoped>
.context-meter {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  height: 44px;
  width: 44px;
  border: 0;
  border-radius: var(--situate-radius-control);
  background: transparent;
  cursor: pointer;
  padding: 0;
  color: var(--situate-muted);
}
.context-meter:hover,
.context-meter[aria-expanded="true"] {
  background: var(--situate-paper);
  color: var(--situate-ink);
}
.context-meter:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
.context-meter svg {
  width: 18px;
  height: 18px;
  fill: none;
  stroke: currentColor;
  stroke-width: 2.5;
}
.context-detail {
  font-size: var(--situate-text-small);
  margin: 0;
  padding: var(--situate-space-3);
  max-inline-size: 30ch;
  line-height: 1.5;
  white-space: pre-line;
  overflow-wrap: anywhere;
}
</style>
