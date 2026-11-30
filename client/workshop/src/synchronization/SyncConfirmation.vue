<script setup lang="ts">
import { computed, useId } from "vue";
import { SituateButton, SituateDialog } from "../ui";
import {
  syncedWorkspaces,
  type SyncAction,
  type SyncPage,
  type SyncRemote,
  type SyncStatus,
  type SyncStore,
} from "./model";

const props = defineProps<{
  page: SyncPage;
  store: SyncStore;
  remote?: SyncRemote;
  status?: SyncStatus;
}>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const title = useId();
const kind = computed(() => props.page.confirmation?.kind);
const device = computed(() =>
  props.page.confirmation?.kind === "revoke"
    ? props.page.confirmation.device
    : "",
);
const labels = {
  stop: ["Stop syncing on this device?", "Stop syncing"],
  "delete-copy": ["Delete synced copy?", "Delete synced copy"],
  "sign-out": ["Sign out on all devices?", "Sign out on all devices"],
  "delete-account": ["Delete Situate account?", "Delete account"],
  revoke: ["Remove device access?", "Remove access"],
} as const;
const label = computed(() => (kind.value ? labels[kind.value] : null));
const destructive = computed(
  () =>
    kind.value === "delete-copy" ||
    (kind.value === "delete-account" && props.page.deleteVerified),
);
</script>

<template>
  <SituateDialog
    :open="!!label"
    :aria-labelledby="title"
    @cancel.prevent="emit('action', { type: 'dismiss-confirm' })"
  >
    <template #header
      ><h2 :id="title">{{ label?.[0] }}</h2></template
    >
    <template v-if="kind === 'stop'">
      <p>
        <strong>{{ remote?.name }}</strong>
      </p>
      <p>
        Your local folder and changes stay on this device. The synced copy and
        access on other devices stay in place.
      </p>
      <p v-if="status && status !== 'idle'">
        Pending changes on this device may not be available elsewhere.
      </p>
    </template>
    <template v-else-if="kind === 'delete-copy'">
      <p>
        <strong>{{ remote?.name }}</strong>
      </p>
      <p>
        Synchronization ends for this workspace on all devices. Local folders
        stay in place, but changes held only in the synced copy will no longer
        be available.
      </p>
    </template>
    <template v-else-if="kind === 'revoke'">
      <p>
        <strong>{{ device }} · {{ remote?.name }}</strong>
      </p>
      <p>
        This device can no longer upload or download changes for this workspace.
        Its local files and access to other workspaces stay in place.
      </p>
    </template>
    <template v-else-if="kind === 'sign-out'">
      <p>
        <strong>{{ page.account }}</strong>
      </p>
      <p>
        Synchronization pauses on all devices for this account. Local and synced
        copies stay in place. Other accounts stay signed in.
      </p>
    </template>
    <template v-else-if="kind === 'delete-account'">
      <p>
        <strong>{{ page.account }}</strong>
      </p>
      <p>
        This ends access and synchronization for this account. Local workspace
        folders stay in place. Copies held only by Situate will no longer be
        available.
      </p>
      <ul v-if="syncedWorkspaces(store, page.account).length">
        <li
          v-for="item in syncedWorkspaces(store, page.account)"
          :key="item.id"
        >
          {{ item.name }}
        </li>
      </ul>
    </template>
    <template #actions>
      <SituateButton
        variant="secondary"
        size="small"
        autofocus
        @click="emit('action', { type: 'dismiss-confirm' })"
        >Cancel</SituateButton
      >
      <SituateButton
        v-if="label"
        :variant="destructive ? 'danger' : 'primary'"
        size="small"
        @click="emit('action', { type: 'accept-confirm' })"
      >
        {{
          kind === "delete-account" && !page.deleteVerified
            ? "Continue to verification"
            : label[1]
        }}
      </SituateButton>
    </template>
  </SituateDialog>
</template>
