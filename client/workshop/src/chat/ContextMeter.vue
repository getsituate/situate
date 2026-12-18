<script setup lang="ts">
import { computed, ref, useId } from "vue";
import { SituateButton, SituatePopover } from "../ui";
import { historyCopy } from "./work-history";
const props = defineProps<{ locale: "en" | "de" }>();
const percent = 64;
const value = computed(() =>
  new Intl.NumberFormat(props.locale, { style: "percent" }).format(
    percent / 100,
  ),
);
const label = computed(
  () => historyCopy[props.locale].context + " " + value.value,
);
const detail = computed(
  () => `${label.value}\n${historyCopy[props.locale].contextDetail}`,
);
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
      <circle cx="10" cy="10" r="8" opacity=".3" />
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
    align="start"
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
