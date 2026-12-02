<script setup lang="ts">
import { SituateButton, SituateIcon } from "../ui";
import copy from "../localization/en.diagnostics.json";

defineProps<{ active: boolean }>();
const emit = defineEmits<{ review: [] }>();
</script>

<template>
  <div class="sr-only" role="status">{{ active ? copy.newIncident : "" }}</div>
  <div v-if="active" class="incident-status">
    <SituateButton
      variant="ghost"
      size="small"
      :aria-label="copy.viewIncident"
      @click="emit('review')"
    >
      <SituateIcon name="info" />{{ copy.newIncident }}
    </SituateButton>
  </div>
</template>

<style scoped>
.incident-status {
  display: flex;
  justify-content: flex-end;
  padding: 2px 12px;
  background: var(--app-navigation-surface);
  border-top: 1px solid var(--situate-line);
}
.incident-status button {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-height: 44px;
  font-size: 13px;
}
.incident-status svg {
  width: 16px;
  height: 16px;
}
</style>
