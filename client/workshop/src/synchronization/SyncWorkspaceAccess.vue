<script setup lang="ts">
import { ref, useId } from "vue";
import { SituateButton, SituateInput } from "../ui";
import type { Workspace } from "../workspaces/api";
import SyncRecoveryKey from "./SyncRecoveryKey.vue";
import copy from "../localization/en.synchronization.json";
import {
  exampleFolder,
  pairingCode,
  recoveryKey,
  type SyncAction,
  type SyncPage,
  type SyncRemote,
} from "./model";

const props = defineProps<{
  page: SyncPage;
  remote: SyncRemote;
  local?: Workspace;
  nextKey: number;
}>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const keyField = useId();
const keyError = useId();
const folderField = useId();
const folder = ref(exampleFolder);
const key = ref("");
const invalidKey = ref(false);

function verifyKey() {
  invalidKey.value = key.value.trim() !== recoveryKey(props.remote.key);
  if (!invalidKey.value) emit("action", { type: "verify-key", key: key.value });
}
</script>

<template>
  <section class="sync-access">
    <template v-if="page.step === 'next'">
      <h3>Unlock this workspace</h3>
      <div class="sync-access-actions">
        <SituateButton
          v-if="remote.devices.length"
          size="small"
          @click="emit('action', { type: 'pair' })"
          >Approve on another device</SituateButton
        >
        <SituateButton
          variant="secondary"
          size="small"
          @click="emit('action', { type: 'use-key' })"
          >Use recovery key</SituateButton
        >
        <SituateButton
          variant="ghost"
          size="small"
          @click="emit('action', { type: 'recovery-options' })"
          >Can’t unlock this workspace?</SituateButton
        >
      </div>
    </template>
    <template v-else-if="page.step === 'pair'">
      <h3>
        {{
          page.approvalDevice ? "Approve new device" : "Waiting for approval"
        }}
      </h3>
      <p v-if="page.approvalDevice">
        Only approve the new device if the codes match.
      </p>
      <p v-else>
        Open this request in Situate on {{ remote.devices[0] }} and compare the
        codes.
      </p>
      <output
        class="pairing-code"
        :aria-label="`Verification code: ${pairingCode}`"
        >{{ pairingCode }}</output
      >
      <div v-if="page.approvalDevice" class="sync-access-actions">
        <SituateButton size="small" @click="emit('action', { type: 'approve' })"
          >Codes match — approve</SituateButton
        >
        <SituateButton
          variant="secondary"
          size="small"
          @click="emit('action', { type: 'reject' })"
          >Don’t approve</SituateButton
        >
      </div>
    </template>
    <form
      v-else-if="page.step === 'use-key'"
      class="sync-access-form"
      @submit.prevent="verifyKey"
    >
      <label :for="keyField">Workspace recovery key</label>
      <SituateInput
        :id="keyField"
        v-model="key"
        required
        autocomplete="off"
        :aria-invalid="invalidKey || undefined"
        :aria-describedby="invalidKey ? keyError : undefined"
      />
      <span v-if="invalidKey" :id="keyError" role="alert">{{
        copy.invalidRecoveryKey.replace("{workspace}", remote.name)
      }}</span>
      <SituateButton size="small" type="submit">Unlock</SituateButton>
    </form>
    <form
      v-else-if="page.step === 'location'"
      class="sync-access-form"
      @submit.prevent="emit('action', { type: 'download', folder })"
    >
      <h3>Download workspace</h3>
      <label :for="folderField">Save in folder</label>
      <SituateInput :id="folderField" v-model="folder" required />
      <SituateButton size="small" type="submit"
        >Download and open</SituateButton
      >
    </form>
    <template v-else-if="page.step === 'downloading'">
      <h3>Downloading workspace</h3>
      <p role="status">{{ page.location }}</p>
      <progress aria-label="Downloading workspace" />
    </template>
    <template v-else-if="page.step === 'reconnect-copy' && local">
      <h3>Reconnect existing copy</h3>
      <p>{{ local.display }}</p>
      <p>
        Situate keeps this folder and combines its changes with the synced copy.
      </p>
      <SituateButton
        size="small"
        @click="emit('action', { type: 'open-local-copy' })"
        >Reconnect and open</SituateButton
      >
    </template>
    <template v-else-if="page.step === 'recovery-options'">
      <h3>Recover workspace access</h3>
      <template v-if="local">
        <p>
          If you have no authorized device or recovery key, you can start
          synchronization from your local copy.
        </p>
        <SituateButton size="small" @click="emit('action', { type: 'restart' })"
          >Restart sync from a local copy</SituateButton
        >
      </template>
      <p v-else>
        Without an authorized device, the recovery key, or a usable local copy,
        this workspace can’t be recovered.
      </p>
    </template>
    <template v-else-if="page.step === 'restart-confirm' && local">
      <h3>Restart synchronization?</h3>
      <p>{{ local.display }}</p>
      <p>
        Changes stored only in the old synced copy can’t be recovered without
        its key. Copies on other devices remain.
      </p>
      <SituateButton size="small" @click="emit('action', { type: 'restart' })"
        >Continue</SituateButton
      >
    </template>
    <template v-else-if="page.step === 'restart-key'">
      <h3>Save a recovery key</h3>
      <SyncRecoveryKey
        :form="`${keyField}-restart`"
        :version="nextKey"
        :replacing="false"
        @saved="emit('action', { type: 'key-saved' })"
      />
      <SituateButton size="small" type="submit" :form="`${keyField}-restart`"
        >Start synchronization</SituateButton
      >
    </template>
  </section>
</template>

<style scoped>
.sync-access {
  max-inline-size: 30rem;
  overflow-wrap: anywhere;
}
.sync-access-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
}
.sync-access-form {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-2);
}
.sync-access-form :deep(.situate-input) {
  inline-size: 100%;
  max-inline-size: none;
}
.pairing-code {
  display: block;
  margin-block: var(--situate-space-4);
  font-size: var(--situate-text-lead);
  font-variant-numeric: tabular-nums;
}
</style>
