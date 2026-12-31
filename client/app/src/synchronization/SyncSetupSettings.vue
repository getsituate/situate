<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  ref,
  useId,
  useTemplateRef,
} from "vue";
import { localizeError, t, type MessageKey } from "@situate/localization";
import { SituateButton, SituateCheckbox, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncRecoveryKeyValue from "./SyncRecoveryKeyValue.vue";
import SyncSignIn from "./SyncSignIn.vue";
import SyncLinkedAccount from "./SyncLinkedAccount.vue";
import SyncUploadProgress from "./SyncUploadProgress.vue";
import { showSetupIncident } from "./setup-incident";
import { syncStatusLabel } from "./status-label";
import {
  workspaceSyncSetup,
  type PreviousConnection,
  type SetupStatus,
  type Transfer,
} from "./setup";

const props = defineProps<{
  scope: string;
  status: SetupStatus;
  linkedEmail?: string;
  transfer: Transfer | null;
  workspaceDisplay?: string;
  afterPrevious?: boolean;
}>();
const emit = defineEmits<{
  status: [status: SetupStatus, previous?: PreviousConnection];
}>();
const id = useId();
const action = useTemplateRef<InstanceType<typeof SituateButton>>("action");
const heading = useTemplateRef<HTMLElement>("heading");
const step = ref<"signIn" | "prepare" | "key" | "resume" | "upload">();
const error = ref<MessageKey>();
const key = ref("");
const saved = ref(false);
const interrupted = computed(() => props.transfer?.state === "attention");
const email = ref("");
let attemptId = "";
let confirmationId = "";
const startingAgain = ref(false);
let active = true;

function begin() {
  startingAgain.value =
    props.status === "localAfterPrevious" || !!props.afterPrevious;
  attemptId = crypto.randomUUID();
  step.value = "signIn";
}

function clearDraft() {
  key.value = "";
  saved.value = false;
  confirmationId = "";
  const id = attemptId;
  attemptId = "";
  if (id)
    void workspaceSyncSetup(props.scope, {
      action: "cancel",
      attemptId: id,
    }).catch(() => {});
}

async function close() {
  clearDraft();
  step.value = undefined;
  await nextTick();
  if (!error.value) focusAction();
}

onBeforeUnmount(() => {
  active = false;
  if (step.value !== "upload") clearDraft();
});

async function refresh() {
  const reply = await workspaceSyncSetup(props.scope, { action: "status" });
  if (active && reply.kind === "status" && reply.status)
    emit("status", reply.status, reply.previous);
}

async function prepare(address: string) {
  email.value = address;
  step.value = "prepare";
  const id = attemptId;
  try {
    const reply = await workspaceSyncSetup(props.scope, {
      action: "prepare",
      email: address,
      attemptId: id,
    });
    if (!active || attemptId !== id) return;
    if (reply.kind === "published") {
      emit("status", "published");
      await close();
    } else if (reply.kind === "key") {
      key.value = reply.key;
      confirmationId = reply.confirmationId;
      step.value = "key";
      emit("status", "pending");
    } else if (reply.kind === "resume") {
      step.value = "resume";
      emit("status", "pending");
    } else throw new Error();
  } catch (cause) {
    if (!active || attemptId !== id) return;
    error.value = problem(cause);
    await close();
    if (active && !error.value)
      showSetupIncident(props.scope, "syncSetup.prepareFailed");
    await refresh().catch(() => {});
  }
}

function problem(cause: unknown) {
  switch (cause) {
    case "syncSetup.connectionFailed":
    case "syncSetup.signInAgain":
    case "syncSetup.otherAccount":
    case "syncSetup.capacity":
    case "syncExchange.snapshotTooLarge":
    case "syncSetup.workspaceBusy":
    case "syncSetup.unsupportedWorkspace":
    case "syncSetup.fileHistoryUnavailable":
    case "syncSetup.workspacePreparationFailed":
      return cause;
  }
}

async function upload() {
  if (step.value !== "resume" && (step.value !== "key" || !saved.value)) return;
  const id = attemptId;
  const request =
    step.value === "key"
      ? {
          action: "startUpload" as const,
          email: email.value,
          attemptId: id,
          confirmationId,
        }
      : { action: "resumeUpload" as const, email: email.value, attemptId: id };
  confirmationId = "";
  step.value = "upload";
  key.value = "";
  saved.value = false;
  await nextTick();
  heading.value?.focus();
  try {
    const reply = await workspaceSyncSetup(props.scope, request);
    if (!active) return;
    if (reply.kind !== "published") throw new Error();
    emit("status", "published");
  } catch (cause) {
    if (!active) return;
    error.value = problem(cause) ?? "syncSetup.uploadUnconfirmed";
    await refresh().catch(() => {});
  } finally {
    if (active) await close();
  }
}

const reportable = computed(() => {
  const code = error.value;
  return code === "syncSetup.fileHistoryUnavailable" ||
    code === "syncSetup.unsupportedWorkspace" ||
    code === "syncSetup.uploadUnconfirmed"
    ? code
    : undefined;
});

async function report() {
  const code = reportable.value;
  if (!code) return;
  await dismissError();
  if (active) showSetupIncident(props.scope, code, "report");
}

function focusAction() {
  const target = action.value?.element ?? heading.value;
  target?.scrollIntoView({ block: "nearest" });
  target?.focus();
}

async function dismissError() {
  error.value = undefined;
  await nextTick();
  focusAction();
}
defineExpose({ focusStatus: () => heading.value?.focus() });
</script>

<template>
  <section class="settings-group sync-setup" :aria-labelledby="`${id}-status`">
    <div class="sync-setup-heading">
      <h3 :id="`${id}-status`" ref="heading" tabindex="-1">
        {{ syncStatusLabel({ status, transfer }) }}
      </h3>
      <slot name="help" :interrupted="interrupted" />
    </div>
    <SyncLinkedAccount :email="step === 'upload' ? email : linkedEmail" />
    <p
      v-if="step === 'prepare' || (step === 'upload' && !transfer)"
      role="status"
    >
      {{ t("syncSetup.preparing") }}
    </p>
    <p v-else-if="transfer?.state === 'waitingForReplies'" role="status">
      {{ t("syncSetup.uploadAfterReplies") }}
    </p>
    <template v-else-if="transfer?.state === 'working'">
      <SyncUploadProgress :progress="transfer.progress" />
      <p>{{ t("syncSetup.uploadingHelp") }}</p>
    </template>
    <p v-else-if="status === 'published'">{{ t("syncSetup.publishedHelp") }}</p>
    <template v-else-if="status !== 'linked'">
      <SyncUploadProgress
        v-if="transfer?.state === 'attention' && transfer.progress"
        :progress="transfer.progress"
        paused
      />
      <p
        v-if="
          (!interrupted && status !== 'local') ||
          (transfer?.state === 'attention' && transfer.capacity)
        "
      >
        {{
          t(
            interrupted
              ? "syncClose.capacity"
              : status === "localAfterPrevious"
                ? "syncSetup.localDescription"
                : "syncSetup.pendingHelp",
          )
        }}
      </p>
      <SituateButton ref="action" type="button" size="small" @click="begin">
        {{
          t(
            status === "localAfterPrevious"
              ? "syncConnection.setUpAgain"
              : status === "local"
                ? "syncSetup.begin"
                : "syncSetup.continueSetup",
          )
        }}
      </SituateButton>
    </template>
  </section>
  <SyncSignIn
    v-if="step === 'signIn'"
    setup
    :choose="!transfer"
    @close="close"
    @continue="prepare"
  />
  <SituateDialog
    :open="step === 'key' || step === 'resume'"
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="close"
  >
    <template #header>
      <h2 :id="`${id}-title`" tabindex="-1">
        {{ t(step === "key" ? "syncSetup.saveKey" : "syncSetup.resume") }}
      </h2>
    </template>
    <form :id="id" class="sync-setup-key" @submit.prevent="upload">
      <p>{{ t("syncManagement.account", { email }) }}</p>
      <template v-if="step === 'key'">
        <p v-if="startingAgain && workspaceDisplay">
          {{ t("syncConnection.localFolder", { folder: workspaceDisplay }) }}
        </p>
        <p v-if="startingAgain">{{ t("syncConnection.setUpAgainEffect") }}</p>
        <p>{{ t("syncSetup.encryption") }}</p>
        <p>{{ t("syncSetup.recoveryAccess") }}</p>
        <p>{{ t("syncSetup.recoveryStorage") }}</p>
        <SyncRecoveryKeyValue :value="key" />
        <label :for="`${id}-saved`">
          <SituateCheckbox :id="`${id}-saved`" v-model="saved" required />
          {{ t("syncSetup.saved") }}
        </label>
      </template>
      <p v-else-if="step === 'resume'">{{ t("syncSetup.pendingHelp") }}</p>
    </form>
    <template #actions>
      <SituateButton variant="secondary" type="button" @click="close">
        {{ t("workspace.close") }}
      </SituateButton>
      <SituateButton
        :form="id"
        type="submit"
        :disabled="step === 'key' && !saved"
      >
        {{ t(step === "key" ? "syncSetup.startUpload" : "syncSetup.resume") }}
      </SituateButton>
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="dismissError"
  >
    <template #actions>
      <SituateButton v-if="reportable" variant="secondary" @click="report">{{
        t("errorRecovery.report")
      }}</SituateButton>
    </template>
  </ErrorDialog>
</template>

<style scoped>
.sync-setup-heading {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
}
.sync-setup-key {
  display: grid;
  gap: var(--situate-space-3);
}
.sync-setup-key p {
  margin: 0;
}
.sync-setup-key label {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-block-size: var(--situate-target-min);
}
</style>
