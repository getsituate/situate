<script setup lang="ts">
import { SituateLoading } from "../ui";
import copy from "../localization/en.tabs.json";
import type { ReplyMarker } from "./model";

defineProps<{ marker: ReplyMarker; working?: boolean; unread?: boolean }>();
</script>

<template>
  <span
    v-if="working"
    class="reply-indicator"
    data-marker="working"
    :title="copy.working"
    aria-hidden="true"
  >
    <SituateLoading placement="inline" :pending="true" :label="copy.working" />
  </span>
  <span
    v-if="unread"
    class="reply-indicator"
    :data-marker="marker"
    :title="copy.unread"
    aria-hidden="true"
  >
    <svg
      v-if="marker === 'bend'"
      viewBox="0 0 32 32"
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      stroke-linecap="round"
    >
      <path d="M7 25V13a9 9 0 0 1 18 0v12" stroke-width="7" />
      <path d="M13 10.5v4m6-4v4" stroke-width="2.4" />
    </svg>
    <svg v-else viewBox="0 0 16 16" width="16" height="16" fill="currentColor">
      <circle cx="8" cy="8" r="4" />
    </svg>
  </span>
</template>

<style scoped>
.reply-indicator {
  display: inline-grid;
  place-items: center;
  flex: 0 0 16px;
  width: 16px;
  height: 16px;
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.reply-indicator :deep(.loading-symbol) {
  color: var(--situate-muted);
}
.reply-indicator :deep(.loading-art) {
  margin: 0;
}
.reply-indicator :deep(.situate-loading > span) {
  display: none;
}
</style>
