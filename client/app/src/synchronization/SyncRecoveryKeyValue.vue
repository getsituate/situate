<script setup lang="ts">
import { SituateIcon } from "@situate/ui";

defineProps<{ value: string }>();
</script>

<template>
  <div class="recovery-key">
    <SituateIcon name="key" />
    <code tabindex="0" dir="ltr" data-localization-content="user">{{
      value
    }}</code>
  </div>
</template>

<style scoped>
.recovery-key {
  display: flex;
  align-items: flex-start;
  gap: var(--situate-space-3);
  min-inline-size: 0;
  padding: var(--situate-space-3);
  border: var(--situate-stroke-divider) solid var(--situate-control-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
}
.recovery-key code {
  user-select: all;
  overflow-wrap: anywhere;
}
</style>
