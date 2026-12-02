<script setup lang="ts">
import { SituateIconButton } from "../ui";
import copy from "../localization/en.tabs.json";
import PaneHistory from "./PaneHistory.vue";
import type { Pane } from "./model";

defineProps<{
  pane: Pane;
  title: string;
  optionsId?: string;
  optionsOpen?: boolean;
}>();
const emit = defineEmits<{
  history: [delta: -1 | 1];
  options: [event: MouseEvent | KeyboardEvent];
}>();
</script>

<template>
  <div class="pane-controls">
    <PaneHistory :pane="pane" @navigate="emit('history', $event)" />
    <SituateIconButton
      class="pane-options-trigger"
      icon="split"
      :label="`${copy.paneOptions}: ${title}`"
      aria-haspopup="menu"
      :aria-expanded="optionsOpen"
      :popovertarget="optionsId"
      @click.prevent="emit('options', $event)"
      @keydown.down.exact.prevent="emit('options', $event)"
      @keydown.up.exact.prevent="emit('options', $event)"
    />
  </div>
</template>

<style scoped>
.pane-controls {
  display: flex;
  flex: 0 0 auto;
  align-items: center;
}
</style>
