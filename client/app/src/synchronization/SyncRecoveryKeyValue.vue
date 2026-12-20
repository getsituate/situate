<script setup lang="ts">
import { t } from "@situate/localization";
import { SituateIcon } from "@situate/ui";

defineProps<{ value: string }>();

function selectKey(event: FocusEvent) {
  window.getSelection()?.selectAllChildren(event.currentTarget as HTMLElement);
}
</script>

<template>
  <div class="recovery-key">
    <SituateIcon name="key" />
    <span
      role="textbox"
      aria-readonly="true"
      :aria-label="t('syncRestore.key')"
      tabindex="0"
      dir="ltr"
      @focus="selectKey"
      ><code data-localization-content="user">{{ value }}</code></span
    >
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
