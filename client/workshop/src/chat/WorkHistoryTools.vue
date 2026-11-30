<script setup lang="ts">
import { computed } from "vue";
import { SituateDisclosure, SituateIcon } from "../ui";
import type { Call } from "./model";
import WorkHistoryToolDetails from "./WorkHistoryToolDetails.vue";
import {
  historyCallLabel,
  historyCopy,
  historyToolLabel,
} from "./work-history";

const props = withDefaults(
  defineProps<{
    calls: Call[];
    category: NonNullable<Call["category"]>;
    locale?: "en" | "de";
  }>(),
  { locale: "en" },
);
const categoryIcon = computed(() =>
  props.category === "read"
    ? "notes"
    : props.category === "search"
      ? "search"
      : props.category === "web"
        ? "globe"
        : "folder",
);
const callStates = {
  error: "failed",
  working: "running",
  cancelled: "stoppedState",
} as const;
const groupState = computed(() =>
  props.calls.some((call) => call.state === "error")
    ? "failed"
    : props.calls.some((call) => call.state === "working")
      ? "running"
      : props.calls.some((call) => call.state === "cancelled")
        ? "stoppedState"
        : undefined,
);
</script>

<template>
  <SituateDisclosure class="history-tools" custom-indicator>
    <template #label>
      <SituateIcon :name="categoryIcon" />
      <span>{{ historyToolLabel(calls, category, locale) }}</span>
      <span v-if="groupState" class="group-state">{{
        historyCopy[locale][groupState]
      }}</span>
      <span class="history-chevron" aria-hidden="true">›</span>
    </template>
    <div class="history-calls">
      <SituateDisclosure
        v-for="call in calls"
        :key="call.id"
        class="history-call"
        custom-indicator
      >
        <template #label>
          <span class="call-icon">
            <SituateIcon :name="call.pluginName ? 'plugins' : categoryIcon" />
          </span>
          <span class="call-title">
            <span class="call-label">{{ historyCallLabel(call, locale) }}</span>
            <span
              v-if="call.pluginName"
              class="call-plugin"
              :aria-label="
                historyCopy[locale].pluginSource.replace(
                  '{plugin}',
                  call.pluginName,
                )
              "
              >{{ call.pluginName }}</span
            >
            <span
              v-if="call.state && call.state !== 'complete'"
              class="call-state"
              :data-state="call.state"
              >{{ historyCopy[locale][callStates[call.state]] }}</span
            >
          </span>
          <SituateIcon name="chevron" class="call-chevron" />
        </template>
        <WorkHistoryToolDetails :call="call" :locale="locale" />
      </SituateDisclosure>
    </div>
  </SituateDisclosure>
</template>

<style scoped>
.history-tools {
  margin: 4px 0;
  min-width: 0;
}
.history-tools > :deep(summary) {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: var(--situate-target-min);
  list-style: none;
  color: var(--situate-muted);
  font-size: 13px;
  border-radius: 6px;
  padding: 4px 6px;
}
.history-tools :deep(summary::-webkit-details-marker) {
  display: none;
}
.history-tools > :deep(summary > svg) {
  width: 16px;
  height: 16px;
  flex: 0 0 16px;
}
.history-chevron {
  display: inline-block;
  font-size: 18px;
  line-height: 1;
  margin-inline-start: 2px;
}
@media (prefers-reduced-motion: no-preference) {
  .history-chevron {
    transition: transform var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
}
.history-tools[open] > :deep(summary) > .history-chevron {
  transform: rotate(90deg);
}
.group-state {
  margin-inline-start: auto;
  font-size: 11px;
}
.history-calls {
  --call-inset: var(--situate-space-3);
  margin-inline-start: 14px;
  padding-inline-start: var(--call-inset);
  border-inline-start: var(--situate-stroke-divider) solid var(--situate-line);
}
.history-call {
  position: relative;
  border: var(--situate-stroke-divider) solid transparent;
  border-radius: var(--situate-radius-control);
}
.history-call > :deep(summary) {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-2);
  padding: var(--situate-space-2) var(--call-inset);
  min-height: var(--situate-target-min);
  list-style: none;
  border-radius: calc(var(--situate-radius-control) - 1px);
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
}
.call-icon {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border-radius: var(--situate-radius-small);
}
.call-icon .situate-icon,
.call-chevron {
  width: 16px;
  height: 16px;
}
.call-chevron {
  rotate: -90deg;
}
.call-chevron:dir(rtl) {
  rotate: 90deg;
}
.call-title {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: var(--situate-space-1) var(--situate-space-2);
  min-width: 0;
  overflow-wrap: anywhere;
}
.call-label {
  font-weight: var(--situate-weight-emphasis);
}
.call-plugin,
.call-state {
  font-size: 0.75rem;
  color: var(--situate-muted);
}
.call-state {
  padding-inline: var(--situate-space-2);
  border-radius: var(--situate-radius-pill);
  background: var(--situate-paper);
}
.call-state[data-state="working"] {
  background: var(--situate-lilac);
  color: var(--situate-violet-deep);
}
.call-state[data-state="error"] {
  background: var(--situate-note);
  color: var(--situate-ink);
}
.history-call[open] {
  margin-block-end: var(--situate-space-2);
  border-color: var(--situate-line);
  background: color-mix(
    in srgb,
    var(--situate-surface) 60%,
    var(--situate-paper)
  );
  box-shadow: 0 2px 0 var(--situate-paper);
}
.history-call[open]::before {
  content: "";
  position: absolute;
  inset-block-start: 22px;
  inset-inline-end: 100%;
  inline-size: calc(var(--call-inset) + 1px);
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
  pointer-events: none;
}
.history-call[open] > :deep(summary) {
  border-end-start-radius: 0;
  border-end-end-radius: 0;
  border-block-end: var(--situate-stroke-divider) solid var(--situate-line);
  background: var(--situate-lilac);
  color: var(--situate-ink);
}
.history-call[open] .call-icon {
  background: var(--situate-surface);
  color: var(--situate-violet-deep);
}
.history-call[open] .call-chevron {
  rotate: 0deg;
}
@media (hover: hover) {
  .history-tools > :deep(summary:hover),
  .history-call:not([open]) > :deep(summary:hover) {
    background: var(--situate-paper);
    color: var(--situate-ink);
  }
}
@media (prefers-reduced-motion: no-preference) {
  .call-chevron {
    transition: rotate var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
  .history-call[open] > .history-call-data {
    animation: unfold-call var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
  @keyframes unfold-call {
    from {
      opacity: 0;
      transform: translateY(-4px);
    }
  }
}
@container (max-width: 420px) {
  .history-calls {
    --call-inset: var(--situate-space-2);
  }
}
</style>
