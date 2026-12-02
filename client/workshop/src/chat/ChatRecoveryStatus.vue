<script setup lang="ts">
import { computed, useTemplateRef } from "vue";
import { SituateButton } from "../ui";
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
  focusInvestigation: () => investigationButton.value?.[0]?.element?.focus(),
});
</script>

<template>
  <div v-for="row in rows" :key="row.key" class="recovery-status">
    <h3>{{ row.title }}</h3>
    <p>{{ row.summary }}</p>
    <details>
      <summary>
        {{ copy.details }}<span class="sr-only">: {{ row.title }}</span>
      </summary>
      <p>{{ row.evidence }}</p>
    </details>
    <SituateButton
      v-if="row.key === 'diagnostic'"
      ref="investigationButton"
      variant="secondary"
      size="small"
      @click="emit('investigate')"
      >{{ copy.investigate }}</SituateButton
    >
    <template v-if="row.key === 'interrupted'">
      <SituateButton
        variant="secondary"
        size="small"
        :aria-disabled="recovery.checked || undefined"
        @click="!recovery.checked && emit('check')"
        >{{ copy.check }}</SituateButton
      >
      <p role="status">{{ recovery.checked ? copy.checked : "" }}</p>
    </template>
    <template v-if="row.key === 'model'">
      <p v-if="!recovery.answered">{{ copy.answerOnly }}</p>
      <SituateButton
        variant="secondary"
        size="small"
        :aria-disabled="recovery.answered || undefined"
        @click="!recovery.answered && emit('answer')"
        >{{ copy.continue }}</SituateButton
      >
      <p role="status">{{ recovery.answered ? copy.continued : "" }}</p>
    </template>
  </div>
</template>

<style scoped>
.recovery-status {
  display: grid;
  justify-items: start;
  gap: 6px;
  padding: 12px 14px;
  margin-block: 8px;
  border: 1px solid var(--situate-line);
  border-inline-start: 3px solid var(--situate-muted);
  border-radius: 8px;
  overflow-wrap: anywhere;
}
.recovery-status h3,
.recovery-status p {
  margin: 0;
  font-size: 14px;
  line-height: 1.5;
}
.recovery-status details {
  color: var(--situate-muted);
  font-size: 13px;
}
.recovery-status summary {
  cursor: pointer;
  padding-block: 6px;
}
.recovery-status [role="status"]:empty {
  margin-block-start: -6px;
}
</style>
