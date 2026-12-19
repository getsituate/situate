<script setup lang="ts">
import { useId } from "vue";

defineProps<{
  label: string;
  path: string;
  fields?: string;
  hasError?: boolean;
}>();
const labelId = useId();
</script>

<template>
  <div class="path-preview" :class="{ 'has-error': hasError }">
    <span :id="labelId">{{ label }}</span>
    <output :for="fields" :aria-labelledby="labelId">{{ path }}</output>
    <slot />
  </div>
</template>

<style scoped>
.path-preview {
  background: var(--situate-lilac);
  padding: var(--situate-space-4) 20px;
  border-radius: var(--situate-radius-control);
  margin-block-start: var(--situate-space-6);
}
.path-preview > span {
  font-size: 12px;
  color: var(--situate-muted);
  display: block;
  margin-block-end: 6px;
}
.path-preview.has-error {
  background: var(--situate-paper);
  outline: 1px solid var(--situate-control-line);
}
.path-preview output {
  display: block;
  font: var(--situate-text-caption)/1.65 var(--situate-font-mono);
  overflow-wrap: anywhere;
}
</style>
