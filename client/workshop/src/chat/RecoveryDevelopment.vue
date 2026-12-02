<script setup lang="ts">
import { computed, useTemplateRef } from "vue";
import { SituateButton } from "../ui";
import PluginDevelopment from "../plugins/PluginDevelopment.vue";
import {
  createPluginState,
  currentDevelopment,
  startPluginDevelopment,
} from "../plugins/model";
import copy from "../localization/en.chat-recovery.json";
import type { ChatRecovery } from "./recovery";
import type { Event } from "./model";

type Investigation = NonNullable<ChatRecovery["investigation"]>;
const props = defineProps<{
  investigation: Investigation;
  title: string;
  reply: string;
}>();
const emit = defineEmits<{ update: [investigation: Investigation] }>();
const back = useTemplateRef<InstanceType<typeof SituateButton>>("back");
defineExpose({ focus: () => back.value?.element?.focus() });

const state = computed(() => {
  const next = createPluginState("plugins-empty");
  startPluginDevelopment(next, props.investigation.draft);
  const current = currentDevelopment(next)!;
  current.title = props.title;
  current.filesOpen = false;
  return next;
});
const events = computed(() =>
  props.investigation.submissions.flatMap((text, index): Event[] => [
    { kind: "message", id: `assignment-${index}`, speaker: "user", text },
    {
      kind: "message",
      id: `finding-${index}`,
      speaker: "assistant",
      text: props.reply,
    },
  ]),
);
function submit() {
  const { draft, submissions } = props.investigation;
  if (!draft.trim()) return;
  emit("update", {
    ...props.investigation,
    draft: "",
    submissions: [...submissions, draft],
  });
}
</script>

<template>
  <div class="recovery-development">
    <PluginDevelopment
      :state="state"
      :context-events="events"
      embedded
      review-assignment
      @update:state="
        emit('update', {
          ...investigation,
          draft: currentDevelopment($event)!.draft,
        })
      "
      @submit-assignment="submit"
    >
      <template v-if="$slots.navigation" #corner-navigation
        ><slot name="navigation"
      /></template>
      <template #corner-actions>
        <SituateButton
          ref="back"
          variant="secondary"
          size="small"
          @click="emit('update', { ...investigation, open: false })"
          >{{ copy.back }}</SituateButton
        >
      </template>
    </PluginDevelopment>
  </div>
</template>

<style scoped>
.recovery-development {
  min-width: 0;
  min-height: 0;
  border-inline-start: 1px solid var(--situate-line);
}
</style>
