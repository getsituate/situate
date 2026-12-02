<script setup lang="ts">
import { computed, useTemplateRef } from "vue";
import { SituateButton, SituateIcon } from "../ui";
import copy from "../localization/en.chat-recovery.json";
import { recoveryRows, type ChatRecovery } from "./recovery";

const props = defineProps<{ recovery: ChatRecovery }>();
const emit = defineEmits<{
  investigate: [];
  check: [];
  answer: [];
}>();
const rows = computed(() => recoveryRows(props.recovery));
const investigationButton = useTemplateRef<
  InstanceType<typeof SituateButton>[]
>("investigationButton");
defineExpose({
  focusInvestigation: () => investigationButton.value?.[0]?.focus(),
});
</script>

<template>
  <div v-if="rows.length" class="recovery-status">
    <div v-for="row in rows" :key="row.key" class="recovery-line">
      <p class="recovery-label">
        <SituateIcon name="issue" class="recovery-icon" />
        {{ row.label
        }}<span v-if="row.note" class="recovery-note">{{
          ` ${row.note}`
        }}</span>
      </p>
      <SituateButton
        v-if="row.action === 'investigate'"
        ref="investigationButton"
        variant="plain"
        @click="emit('investigate')"
        >{{ copy.investigate }}</SituateButton
      >
      <template v-else-if="row.action === 'check'">
        <SituateButton
          variant="plain"
          :aria-disabled="recovery.checked || undefined"
          @click="!recovery.checked && emit('check')"
          >{{ copy.check }}</SituateButton
        >
        <p role="status" class="recovery-note">
          {{ recovery.checked ? copy.checked : "" }}
        </p>
      </template>
      <template v-else-if="row.action === 'answer'">
        <SituateButton
          variant="plain"
          :aria-disabled="recovery.answered || undefined"
          @click="!recovery.answered && emit('answer')"
          >{{ copy.continue }}</SituateButton
        >
        <p role="status" class="recovery-note">
          {{ recovery.answered ? copy.continued : "" }}
        </p>
      </template>
    </div>
  </div>
</template>

<style scoped>
.recovery-status {
  display: grid;
  row-gap: var(--situate-space-1);
  font-size: var(--situate-text-small);
  line-height: var(--situate-leading-body);
  overflow-wrap: anywhere;
}
.recovery-line {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  column-gap: var(--situate-space-3);
  padding-inline-start: 1.6em;
}
.recovery-line p {
  margin: 0;
}
.recovery-label {
  position: relative;
}
.recovery-icon {
  position: absolute;
  inset-inline-start: -1.6em;
  inset-block-start: 0.2em;
  inline-size: 1.15em;
  block-size: 1.15em;
  color: var(--situate-muted);
}
.recovery-note {
  color: var(--situate-muted);
}
.recovery-line button {
  min-block-size: var(--situate-target-min);
  max-inline-size: 100%;
  padding: 0;
  border: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: start;
  text-decoration: underline;
  text-underline-offset: 0.18em;
  cursor: pointer;
}
.recovery-line button[aria-disabled="true"] {
  color: var(--situate-muted);
  text-decoration: none;
  cursor: default;
}
.recovery-line button:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
</style>
