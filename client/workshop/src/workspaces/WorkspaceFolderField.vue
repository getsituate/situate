<script setup lang="ts">
import { useTemplateRef } from "vue";
import { SituateButton, SituateIcon, SituateInput } from "../ui";
import copy from "../localization/en.workspace-folders.json";

defineProps<{
  id: string;
  label: string;
  path: string;
  placeholder?: string;
  describedby?: string;
  disabled?: boolean;
  direct?: boolean;
}>();
const emit = defineEmits<{ choose: [] }>();
const chooseButton =
  useTemplateRef<InstanceType<typeof SituateButton>>("chooseButton");

defineExpose({ focusChooser: () => chooseButton.value?.focus() });
</script>

<template>
  <div class="workspace-folder-field">
    <label :id="`${id}-label`" :for="id">{{ label }}</label>
    <SituateButton
      v-if="direct"
      :id="id"
      ref="chooseButton"
      class="folder-trigger"
      variant="secondary"
      size="small"
      :disabled="disabled"
      :aria-labelledby="`${id}-label ${id}-path ${id}-choose`"
      :aria-describedby="describedby"
      @click="emit('choose')"
    >
      <SituateIcon name="folder" />
      <span :id="`${id}-path`" class="folder-trigger-path">{{ path }}</span>
      <span :id="`${id}-choose`">{{ copy.choose }}</span>
    </SituateButton>
    <div v-else class="directory-field">
      <SituateInput
        :id="id"
        :value="path"
        :placeholder="placeholder"
        :aria-describedby="describedby"
        readonly
      />
      <SituateButton
        variant="secondary"
        size="small"
        type="button"
        ref="chooseButton"
        :disabled="disabled"
        @click="emit('choose')"
        >{{ copy.choose }}</SituateButton
      >
    </div>
  </div>
</template>

<style scoped>
.workspace-folder-field {
  container-type: inline-size;
}
.workspace-folder-field label {
  display: block;
  margin-block-end: var(--situate-space-2);
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
}
.workspace-folder-field .folder-trigger {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-2);
  inline-size: 100%;
  padding-inline: var(--situate-space-3);
  border-radius: var(--situate-radius-control);
  text-align: start;
}
.folder-trigger-path {
  font-size: var(--situate-text-caption);
  font-weight: var(--situate-weight-body);
  overflow-wrap: anywhere;
}
.directory-field {
  display: flex;
  gap: var(--situate-space-2);
}
.directory-field input {
  min-inline-size: 0;
  font-size: var(--situate-text-caption);
}
.directory-field button {
  flex-shrink: 0;
}
@container (max-width: 24rem) {
  .directory-field {
    flex-wrap: wrap;
  }
  .directory-field button {
    inline-size: 100%;
  }
}
</style>
