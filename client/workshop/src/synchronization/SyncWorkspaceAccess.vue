<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from "vue";
import {
  SituateButton,
  SituateDialog,
  SituateInput,
  SituateLoading,
  SituateProgress,
} from "../ui";
import type { Workspace } from "../workspaces/api";
import { useWorkspaceFormServices } from "../workspaces/form-services";
import WorkspaceFolderField from "../workspaces/WorkspaceFolderField.vue";
import WorkspacePathPreview from "../workspaces/WorkspacePathPreview.vue";
import folderCopy from "../localization/en.workspace-folders.json";
import { approver } from "./sessions";
import SyncPairingCode from "./SyncPairingCode.vue";
import SyncRecoveryKey from "./SyncRecoveryKey.vue";
import copy from "../localization/en.synchronization.json";
import {
  exampleFolder,
  recoveryKey,
  type SyncAction,
  type SyncPage,
  type SyncRemote,
  type SyncStore,
} from "./model";

const props = defineProps<{
  page: SyncPage;
  remote: SyncRemote;
  store: SyncStore;
  local?: Workspace;
  allowSeparateCopy?: boolean;
  restartForm?: string;
}>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const keyField = useId();
const keyError = useId();
const problemTitle = useId();
const problemBody = useId();
const parentField = useId();
const folderHint = useId();
const folderField = ref<InstanceType<typeof WorkspaceFolderField>>();
const folder = ref(exampleFolder);
const recoveryAction = ref<InstanceType<typeof SituateButton>>();
const recoveryOptionsAction = ref<InstanceType<typeof SituateButton>>();
const recoveryHeading = ref<HTMLElement>();
watch(
  () => props.page.step,
  (step, previous) => {
    if (props.page.mode === "settings") return;
    if (step === "recovery-options") recoveryHeading.value?.focus();
    else if (previous === "recovery-options" && step === "next")
      recoveryOptionsAction.value?.focus();
  },
  { flush: "post" },
);
const folders = useWorkspaceFormServices();
const reconnecting = computed(
  () => props.page.step === "reconnect-copy" && !!props.local,
);
const existingPath = computed(() => props.local?.display ?? "");
const existingParent = computed(
  () => existingPath.value.slice(0, existingPath.value.lastIndexOf("/")) || "/",
);
const downloadPath = computed(
  () => `${folder.value.replace(/\/+$/, "")}/${props.remote.name}`,
);
const problem = computed(() => {
  switch (props.page.problem) {
    case "approval-declined":
      return { title: copy.declinedTitle, body: copy.declinedBody };
    case "approval-expired":
      return { title: copy.expiredTitle, body: copy.expiredBody };
    case "codes-differ":
      return { title: copy.mismatchTitle, body: copy.mismatchBody };
    case "download-interrupted":
      return {
        title: copy.downloadInterrupted,
        body: copy.downloadInterruptedBody,
      };
    case "folder-exists":
      return {
        title: copy.downloadFolderExists,
        body: copy.downloadFolderExistsBody,
      };
    default:
      return null;
  }
});
const comparing = computed(
  () =>
    props.page.pairing?.comparison === "ready" ||
    props.page.pairing?.comparison === "approverConfirmed",
);
async function chooseFolder() {
  const chosen = await folders.chooseParent(true);
  if (chosen) {
    folder.value = chosen.display;
    if (reconnecting.value && downloadPath.value !== existingPath.value)
      emit("action", { type: "download-separate-copy" });
  }
  await nextTick();
  folderField.value?.focusChooser();
}
async function dismissProblem() {
  emit("action", { type: "dismiss-problem" });
  await nextTick();
  if (props.page.step === "location") folderField.value?.focusChooser();
  else recoveryAction.value?.focus();
}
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
      <p v-if="local">{{ copy.existingCopy }}</p>
      <div class="sync-access-actions">
        <SituateButton
          v-if="approver(store, remote)"
          ref="recoveryAction"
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
          ref="recoveryOptionsAction"
          variant="ghost"
          size="small"
          @click="emit('action', { type: 'recovery-options' })"
          >{{ copy.workspaceRecoveryOptions }}</SituateButton
        >
      </div>
    </template>
    <template v-else-if="page.step === 'pair' && page.pairing">
      <template v-if="comparing">
        <p>
          {{ copy.compareOnDevice.replace("{device}", page.pairing.approver) }}
        </p>
        <SyncPairingCode
          class="sync-pairing-feedback"
          :code="page.pairing.code"
        />
      </template>
      <template v-else>
        <p v-if="page.pairing.comparison === 'requested'">
          {{
            copy.approvalInstructions.replace("{device}", page.pairing.approver)
          }}
        </p>
        <SituateLoading
          class="sync-pairing-feedback"
          pending
          placement="inline"
          :label="
            page.pairing.comparison === 'requested'
              ? copy.approvalPending
              : copy.waitingForConfirmation.replace(
                  '{device}',
                  page.pairing.approver,
                )
          "
        />
      </template>
      <div class="sync-access-actions">
        <SituateButton
          v-if="comparing"
          size="small"
          @click="
            emit('action', {
              type: 'confirm-match',
              requestId: page.pairing.id,
            })
          "
          >{{ copy.codesMatch }}</SituateButton
        >
        <SituateButton
          size="small"
          variant="secondary"
          @click="emit('action', { type: 'use-key' })"
          >Use recovery key</SituateButton
        >
        <SituateButton
          size="small"
          variant="ghost"
          @click="emit('action', { type: 'cancel-pair' })"
          >{{ copy.cancelRequest }}</SituateButton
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
    <template
      v-else-if="
        page.step === 'location' || (reconnecting && allowSeparateCopy)
      "
    >
      <h3>{{ reconnecting ? copy.reconnectTitle : copy.downloadTitle }}</h3>
      <WorkspaceFolderField
        :id="parentField"
        ref="folderField"
        class="sync-download-field"
        :label="copy.downloadParent"
        :path="reconnecting ? existingParent : folder"
        :describedby="local ? folderHint : undefined"
        direct
        @choose="chooseFolder"
      />
      <WorkspacePathPreview
        :label="
          reconnecting ? copy.reconnectPath : folderCopy.newWorkspaceFolder
        "
        :path="reconnecting ? existingPath : downloadPath"
        :fields="parentField"
      />
      <p v-if="local" :id="folderHint">
        {{
          reconnecting ? copy.chooseSeparateFolder : copy.separateCopyDetails
        }}
      </p>
      <SituateButton
        v-if="reconnecting"
        size="small"
        @click="emit('action', { type: 'open-local-copy' })"
        >Reconnect and open</SituateButton
      >
      <SituateButton
        v-else
        :class="{ 'sync-download-action': !local }"
        size="small"
        @click="emit('action', { type: 'download', folder })"
        >Download and open</SituateButton
      >
    </template>
    <template
      v-else-if="page.step === 'downloading' || page.step === 'download-paused'"
    >
      <h3>
        {{
          page.step === "downloading"
            ? "Downloading workspace"
            : copy.downloadPaused
        }}
      </h3>
      <WorkspacePathPreview
        class="sync-transfer-path"
        :label="copy.downloadFolder"
        :path="page.location ?? ''"
      />
      <SituateProgress
        v-if="page.step === 'downloading'"
        label="Downloading workspace"
      />
      <template v-else>
        <p>{{ copy.downloadPausedBody }}</p>
        <SituateButton
          ref="recoveryAction"
          size="small"
          @click="emit('action', { type: 'resume-download' })"
          >{{ copy.resumeDownload }}</SituateButton
        >
      </template>
    </template>
    <template v-else-if="page.step === 'reconnect-copy' && local">
      <h3>{{ copy.reconnectTitle }}</h3>
      <WorkspacePathPreview
        class="sync-reconnect-path"
        :label="copy.reconnectPath"
        :path="local.display"
      />
      <p>{{ copy.reconnectDetails }}</p>
      <SituateButton
        size="small"
        @click="emit('action', { type: 'open-local-copy' })"
        >Reconnect and open</SituateButton
      >
    </template>
    <template v-else-if="page.step === 'recovery-options'">
      <p v-if="page.mode === 'settings' && local">
        {{ copy.workspaceRecoveryLocal }}
      </p>
      <template v-else>
        <h3 ref="recoveryHeading" tabindex="-1">
          {{ copy.workspaceRecoveryTitle }}
        </h3>
        <p>{{ copy.workspaceRecoveryUnavailable }}</p>
      </template>
    </template>
    <template v-else-if="page.step === 'restart-confirm' && local">
      <WorkspacePathPreview
        class="sync-reconnect-path"
        :label="copy.restartSyncFolder"
        :path="local.display"
      />
      <p>{{ copy.restartSyncContents }}</p>
      <p>{{ copy.restartSyncOtherDevices }}</p>
    </template>
    <template
      v-else-if="page.step === 'restart-key' && restartForm && page.restart"
    >
      <SyncRecoveryKey
        :form="restartForm"
        :version="page.restart.key"
        :replacing="false"
        @saved="
          emit('action', {
            type: 'start-restart-upload',
            key: page.restart.key,
          })
        "
      />
    </template>
    <SituateDialog
      :open="!!problem"
      :aria-labelledby="problemTitle"
      :aria-describedby="problemBody"
      @cancel.prevent="dismissProblem"
    >
      <template #header
        ><h2 :id="problemTitle">{{ problem?.title }}</h2></template
      >
      <p :id="problemBody">{{ problem?.body }}</p>
      <template #actions
        ><SituateButton size="small" autofocus @click="dismissProblem"
          >Dismiss</SituateButton
        ></template
      >
    </SituateDialog>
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
.sync-pairing-feedback {
  margin-block: var(--situate-space-4);
}
.sync-download-field,
.sync-reconnect-path {
  margin-block-start: var(--situate-space-4);
}
.sync-access h3:focus {
  outline: none;
}
.sync-download-action {
  margin-block-start: var(--situate-space-4);
}
.sync-transfer-path {
  margin-block: var(--situate-space-4);
}
</style>
