<script setup lang="ts">
import { computed, useId, useTemplateRef, watch } from "vue";
import { SituateButton, SituateDialog, SituateIcon } from "../ui";
import copy from "../localization/en.synchronization.json";
import type { SyncStatus } from "./model";

const props = defineProps<{
  closing?: "trying" | "choice" | "waiting";
  workspace?: string;
  status?: SyncStatus;
  storageLimit: boolean;
}>();
const emit = defineEmits<{
  choose: [choice: "wait" | "close" | "cancel"];
  dismissLimit: [];
}>();
const closeTitle = useId();
const closeReason = useId();
const closeLocal = useId();
const limitTitle = useId();
const checking = useTemplateRef<HTMLElement>("checking");
const keepOpen = useTemplateRef<InstanceType<typeof SituateButton>>("keepOpen");
const reason = computed(() => {
  const message = {
    sending: copy.closeSyncSending,
    offline: copy.closeSyncOffline,
    conflict: copy.closeSyncConflict,
    limit: copy.closeSyncLimit,
    idle: copy.closeSyncUnknown,
  }[props.status ?? "idle"];
  return message.replace(
    "{workspace}",
    () => props.workspace ?? copy.closeSyncWorkspace,
  );
});
watch(
  () => props.closing,
  (phase) => {
    if (phase === "trying") checking.value?.focus();
    if (phase === "waiting") keepOpen.value?.focus();
  },
  { flush: "post" },
);
</script>

<template>
  <div v-if="closing === 'trying'" class="sync-close-scrim">
    <p
      ref="checking"
      class="sync-close-checking"
      role="status"
      tabindex="-1"
      @keydown.esc.prevent="emit('choose', 'cancel')"
    >
      <SituateIcon class="sync-close-activity" name="update" />
      {{ copy.closeSyncChecking }}
    </p>
  </div>
  <SituateDialog
    :open="closing === 'choice' || closing === 'waiting'"
    :aria-labelledby="closeTitle"
    :aria-describedby="`${closeReason} ${closeLocal}`"
    @cancel.prevent="emit('choose', 'cancel')"
  >
    <template #header>
      <h2 :id="closeTitle">
        {{
          closing === "waiting" ? copy.closeSyncWaiting : copy.closeSyncPending
        }}
      </h2>
    </template>
    <p :id="closeReason" class="sync-close-reason" role="status">
      <SituateIcon
        v-if="status === 'sending'"
        class="sync-close-activity"
        name="update"
      />
      <span>{{ reason }}</span>
    </p>
    <p v-if="closing === 'choice'">{{ copy.closeSyncAfterWaiting }}</p>
    <p :id="closeLocal">{{ copy.closeSyncLocalChanges }}</p>
    <template #actions>
      <SituateButton
        ref="keepOpen"
        variant="secondary"
        size="small"
        autofocus
        @click="emit('choose', 'cancel')"
        >{{ copy.closeSyncKeepOpen }}</SituateButton
      >
      <SituateButton
        variant="secondary"
        size="small"
        @click="emit('choose', 'close')"
        >{{ copy.closeSyncCloseNow }}</SituateButton
      >
      <SituateButton
        v-if="closing === 'choice'"
        size="small"
        @click="emit('choose', 'wait')"
        >{{ copy.closeSyncKeepWaiting }}</SituateButton
      >
    </template>
  </SituateDialog>
  <SituateDialog
    :open="storageLimit"
    :aria-labelledby="limitTitle"
    @cancel.prevent="emit('dismissLimit')"
  >
    <template #header
      ><h2 :id="limitTitle">{{ copy.storageLimitTitle }}</h2></template
    >
    <p>
      {{ copy.storageLimitBody }}
    </p>
    <template #actions
      ><SituateButton size="small" autofocus @click="emit('dismissLimit')"
        >Dismiss</SituateButton
      ></template
    >
  </SituateDialog>
</template>

<style scoped>
.sync-close-scrim {
  position: absolute;
  inset: 0;
  z-index: 4;
  display: grid;
  place-items: center;
  padding: var(--situate-space-4);
  background: color-mix(in srgb, var(--situate-ink) 35%, transparent);
}
.sync-close-checking {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
  margin: 0;
  padding: var(--situate-space-3) var(--situate-space-4);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-surface);
  color: var(--situate-ink);
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
  outline: none;
}
.sync-close-reason {
  display: flex;
  align-items: start;
  gap: var(--situate-space-2);
}
.sync-close-reason .sync-close-activity {
  margin-block-start: var(--situate-space-1);
}
@media (prefers-reduced-motion: no-preference) {
  .sync-close-activity {
    animation: sync-close-activity 1.4s linear infinite;
  }
}
@keyframes sync-close-activity {
  to {
    transform: rotate(1turn);
  }
}
</style>
