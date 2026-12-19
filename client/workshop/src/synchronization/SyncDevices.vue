<script setup lang="ts">
import { nextTick, ref, useId, watch } from "vue";
import { SituateButton, SituateDialog } from "../ui";
import copy from "../localization/en.synchronization.json";
import type { SyncAction, SyncPage } from "./model";
import { sessionLabel } from "./sessions";

const props = defineProps<{ page: SyncPage }>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const id = useId();
const heading = ref<HTMLElement>();
watch(
  () => [props.page.confirmation, props.page.problem],
  async ([confirmation, problem], [previous, issue]) => {
    if (
      !confirmation &&
      !problem &&
      (issue || (previous && props.page.sessionNotice))
    ) {
      await nextTick();
      heading.value?.focus();
    }
  },
);
function review(sessionId: number, event: MouseEvent) {
  (event.currentTarget as HTMLElement).focus();
  emit("action", { type: "review-session", id: sessionId });
}
function close() {
  emit("action", { type: "close-sessions" });
}
</script>

<template>
  <SituateDialog
    open
    :aria-labelledby="`${id}-title`"
    :aria-describedby="`${id}-account`"
    @cancel.prevent="close"
  >
    <template #header>
      <h2 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{ copy.signedInDevices }}
      </h2>
    </template>
    <p :id="`${id}-account`">
      <bdi>{{ page.account }}</bdi>
    </p>
    <p v-if="page.sessionNotice" role="status">
      {{ copy.sessionNotice[page.sessionNotice] }}
    </p>
    <ul v-if="page.sessionList?.length" role="list">
      <li v-for="(item, index) in page.sessionList" :key="item.id">
        <strong :id="`${id}-${index}`">{{
          sessionLabel(page.sessionList, item)
        }}</strong>
        <span v-if="item.registration === 'local'">{{
          copy.currentDevice
        }}</span>
        <SituateButton
          v-else
          variant="secondary"
          size="small"
          :aria-describedby="`${id}-${index}`"
          @click="review(item.id, $event)"
          >{{ copy.endSession }}</SituateButton
        >
      </li>
    </ul>
    <template #actions>
      <SituateButton
        variant="secondary"
        size="small"
        autofocus
        @click="close"
        >{{ copy.closeManagement }}</SituateButton
      >
      <SituateButton
        size="small"
        @click="emit('action', { type: 'refresh-sessions' })"
        >{{ copy.refreshSessions }}</SituateButton
      >
    </template>
  </SituateDialog>
</template>

<style scoped>
ul {
  list-style: none;
  margin: 0;
  padding: 0;
}
li {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
  padding-block: var(--situate-space-2);
}
li + li {
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
strong,
bdi {
  min-inline-size: 0;
  overflow-wrap: anywhere;
}
</style>
