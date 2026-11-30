<script lang="ts">
export interface Shortcut {
  keys: string;
  label: string;
}
</script>

<script setup lang="ts">
defineProps<{ label: string }>();
</script>

<template>
  <kbd aria-hidden="true" dir="ltr">{{ label }}</kbd>
</template>

<style scoped>
kbd {
  flex: none;
  font-family: var(--situate-font-body);
  font-size: var(--situate-text-caption);
  font-weight: 400;
  white-space: nowrap;
}
</style>
