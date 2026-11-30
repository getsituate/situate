<script setup lang="ts">
import { useId } from "vue";
import { SituateButton, SituateDialog } from "../ui";
import copy from "../localization/en.synchronization.json";
import { syncStatusLabel, type SyncStatus } from "./model";

defineProps<{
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
const limitTitle = useId();
</script>

<template>
  <SituateDialog
    :open="closing === 'choice' || closing === 'waiting'"
    :aria-labelledby="closeTitle"
    @cancel.prevent="emit('choose', 'cancel')"
  >
    <template #header
      ><h2 :id="closeTitle">
        {{
          closing === "waiting"
            ? "Waiting for synchronization"
            : "Changes still to sync"
        }}
      </h2></template
    >
    <p>
      <strong>{{ workspace }}</strong>
    </p>
    <p v-if="status" role="status">{{ syncStatusLabel(status) }}</p>
    <p>
      Closing now keeps your changes on this device. Other devices may not have
      them yet.
    </p>
    <template #actions>
      <SituateButton
        variant="secondary"
        size="small"
        autofocus
        @click="emit('choose', 'cancel')"
        >Cancel closing</SituateButton
      >
      <SituateButton
        variant="secondary"
        size="small"
        @click="emit('choose', 'close')"
        >Close now</SituateButton
      >
      <SituateButton
        v-if="closing !== 'waiting'"
        size="small"
        @click="emit('choose', 'wait')"
        >Keep waiting</SituateButton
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
