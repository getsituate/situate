<script setup lang="ts">
import { computed, useId } from "vue";
import { SituateButton, SituateDialog } from "../ui";
import copy from "../localization/en.synchronization.json";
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
const scope = useId();
const effect = useId();
const issueId = useId();
const issueTextId = useId();
const kind = computed(() => props.page.confirmation?.kind);
const device = computed(() =>
  props.page.confirmation?.kind === "revoke"
    ? props.page.confirmation.device
    : "",
);
const labels = {
  stop: ["Stop syncing on this device?", "Stop syncing"],
  "delete-copy": ["Delete synced copy?", "Delete synced copy"],
  "sign-out": [copy.signOutEverywhereTitle, copy.signOutEverywhere],
  "delete-account": ["Delete Situate account?", "Delete account"],
  revoke: [copy.revokeTitle, copy.removeDeviceAccess],
} as const;
const keyIssue = computed(() => {
  if (props.page.problem === "key-replacement-failed")
    return {
      title: copy.keyReplacementFailedTitle,
      body: copy.keyReplacementFailedBody,
    };
  if (props.page.problem === "key-replacement-unconfirmed")
    return {
      title: copy.keyReplacementUnconfirmedTitle,
      body: copy.keyReplacementUnconfirmedBody,
    };
  return null;
});
function dismissIssue() {
  emit("action", {
    type: keyIssue.value ? "dismiss-problem" : "dismiss-confirm",
  });
}
const issue = computed(() => {
  if (keyIssue.value) return keyIssue.value;
  if (props.page.problem === "revoke-unconfirmed")
    return {
      title: copy.revokeUnconfirmedTitle,
      body: copy.revokeUnconfirmedBody
        .replace("{device}", device.value)
        .replace("{workspace}", props.remote?.name ?? ""),
    };
  if (props.page.problem === "sign-out-unconfirmed")
    return {
      title: copy.signOutUnconfirmedTitle,
      body: copy.signOutUnconfirmedBody.replace(
        "{account}",
        props.page.account ?? "",
      ),
    };
  return null;
});
const label = computed(() =>
  kind.value && !issue.value ? labels[kind.value] : null,
);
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
    :aria-describedby="
      kind === 'revoke' || kind === 'sign-out'
        ? `${scope} ${effect}`
        : undefined
    "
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
      <p :id="scope">
        <strong>{{
          copy.revokeScope
            .replace("{device}", device)
            .replace("{workspace}", remote?.name ?? "")
        }}</strong>
      </p>
      <p :id="effect">{{ copy.revokeEffect }}</p>
    </template>
    <template v-else-if="kind === 'sign-out'">
      <p :id="scope">
        <strong>{{ page.account }}</strong>
      </p>
      <p :id="effect">{{ copy.signOutEverywhereEffect }}</p>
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
  <SituateDialog
    v-if="issue"
    open
    :aria-labelledby="issueId"
    :aria-describedby="issueTextId"
    @cancel.prevent="dismissIssue"
  >
    <template #header
      ><h2 :id="issueId">{{ issue.title }}</h2></template
    >
    <p :id="issueTextId">{{ issue.body }}</p>
    <template #actions>
      <SituateButton size="small" autofocus @click="dismissIssue">
        {{ copy.closeManagementError }}
      </SituateButton>
    </template>
  </SituateDialog>
</template>
