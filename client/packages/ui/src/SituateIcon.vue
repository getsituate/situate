<script setup lang="ts">
import { icons, type IconName } from "./icons";

defineProps<{ name: IconName }>();
</script>

<template>
  <svg
    class="situate-icon"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.6"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
    focusable="false"
  >
    <path
      :d="icons[name]"
      :fill="name === 'sparkle' ? 'currentColor' : undefined"
    />
    <path
      v-if="name === 'appearance'"
      d="M12 3a9 9 0 0 0 0 18Z"
      fill="currentColor"
      stroke="none"
    />
  </svg>
</template>

<style scoped>
.situate-icon {
  display: block;
  width: 20px;
  height: 20px;
  flex-shrink: 0;
}
</style>
