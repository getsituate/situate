<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { SituateLoading } from "../ui";
import labels from "../localization/en.workspace-actions.json";
import type { Action } from "./api";

defineProps<{ action: Action }>();

const visible = ref(false);
let timer: ReturnType<typeof setTimeout>;
onMounted(() => {
  timer = setTimeout(() => (visible.value = true), 200);
});
onBeforeUnmount(() => clearTimeout(timer));
</script>

<template>
  <div class="workspace-action-status" :data-visible="visible || null">
    <SituateLoading :pending="visible" :label="labels[action]" />
  </div>
</template>

<style scoped>
.workspace-action-status {
  position: absolute;
  inset: 0;
  z-index: 4;
  display: grid;
  place-items: center;
  padding: var(--situate-space-4);
}
.workspace-action-status[data-visible]::before {
  content: "";
  position: absolute;
  inset: 0;
  background: color-mix(in srgb, var(--situate-ink) 35%, transparent);
}
.workspace-action-status .situate-loading[data-pending] {
  position: relative;
  padding: var(--situate-space-4) var(--situate-space-6);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-space-4);
  background: var(--situate-surface);
  box-shadow: 0 16px 48px
    color-mix(in srgb, var(--situate-ink) 15%, transparent);
}
@media (prefers-reduced-motion: no-preference) {
  .workspace-action-status[data-visible]::before {
    animation: workspace-scrim-in var(--situate-duration-feedback)
      var(--situate-ease-settle);
  }
  @keyframes workspace-scrim-in {
    from {
      opacity: 0;
    }
  }
}
</style>
