<script setup lang="ts">
import { SituateIconButton } from "@situate/ui";
import { t } from "@situate/localization";
import PaneHistory from "./PaneHistory.vue";
import type { Pane } from "../model";
import type { ShortcutLookup } from "../shortcuts";

defineProps<{
  pane: Pane;
  title: string;
  optionsId?: string;
  optionsOpen?: boolean;
  closable?: boolean;
  shortcut?: ShortcutLookup;
}>();
const emit = defineEmits<{
  history: [delta: -1 | 1];
  options: [event: Event];
  close: [];
}>();
</script>

<template>
  <div class="pane-controls">
    <PaneHistory
      :pane="pane"
      :shortcut="shortcut"
      @navigate="emit('history', $event)"
    />
    <SituateIconButton
      class="pane-options-trigger"
      icon="split"
      :label="t('layoutUi.namedPaneOptions', { title })"
      aria-haspopup="menu"
      :aria-expanded="optionsOpen"
      :popovertarget="optionsId"
      @click.prevent="emit('options', $event)"
      @keydown.down.exact.prevent="emit('options', $event)"
      @keydown.up.exact.prevent="emit('options', $event)"
    />
    <SituateIconButton
      v-if="closable"
      icon="close"
      :label="t('layoutUi.closePane')"
      @click="emit('close')"
    />
  </div>
</template>

<style scoped>
.pane-controls {
  display: flex;
  flex: 0 0 auto;
  align-items: center;
  gap: var(--situate-space-1);
}
</style>
