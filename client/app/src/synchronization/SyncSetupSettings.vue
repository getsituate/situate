<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  ref,
  useId,
  useTemplateRef,
} from "vue";
import {
  formatNumber,
  localizeError,
  t,
  type MessageKey,
} from "@situate/localization";
import {
  SituateButton,
  SituateCheckbox,
  SituateDialog,
  SituateInfoButton,
  SituateProgress,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncSignIn from "./SyncSignIn.vue";
import { workspaceSyncSetup, type SetupStatus, type Transfer } from "./setup";

const props = defineProps<{
  scope: string;
  status: SetupStatus;
  transfer: Transfer | null;
}>();
const emit = defineEmits<{ status: [status: SetupStatus] }>();
const id = useId();
const action = useTemplateRef<InstanceType<typeof SituateButton>>("action");
const heading = useTemplateRef<HTMLElement>("heading");
const step = ref<"signIn" | "prepare" | "key" | "resume" | "upload">();
const error = ref<MessageKey>();
const key = ref("");
const saved = ref(false);
const uploadProgress = computed(() => props.transfer?.progress);
const working = computed(() => props.transfer?.state === "working");
const interrupted = computed(
  () => !working.value && props.transfer?.state === "attention",
);
const volume = computed(() => {
  if (!uploadProgress.value) return undefined;
  const megabytes = (bytes: number) =>
    formatNumber(bytes / 1_000_000, undefined, { maximumFractionDigits: 2 });
  return t("syncSetup.uploadVolume", {
    uploaded: megabytes(uploadProgress.value.uploaded),
    total: megabytes(uploadProgress.value.total),
  });
});
let email = "";
let attemptId = "";
let confirmationId = "";
let active = true;

function begin() {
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
  if (!error.value) (action.value?.element ?? heading.value)?.focus();
}

onBeforeUnmount(() => {
  active = false;
  if (step.value !== "upload") clearDraft();
});

async function refresh() {
  const reply = await workspaceSyncSetup(props.scope, { action: "status" });
  if (active && reply.kind === "status" && reply.status)
    emit("status", reply.status);
}

async function prepare(address: string) {
  email = address;
  step.value = "prepare";
  const id = attemptId;
  try {
    const reply = await workspaceSyncSetup(props.scope, {
      action: "prepare",
      email,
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
    error.value = problem(cause, "syncSetup.prepareFailed");
    await close();
    await refresh().catch(() => {});
  }
}

function problem(cause: unknown, fallback: MessageKey): MessageKey {
  switch (cause) {
    case "syncSetup.otherAccount":
      return "syncSetup.otherAccount";
    case "syncSetup.capacity":
      return "syncSetup.capacity";
    case "syncSetup.workspaceBusy":
      return "syncSetup.workspaceBusy";
    case "syncSetup.unsupportedWorkspace":
      return "syncSetup.unsupportedWorkspace";
    default:
      return fallback;
  }
}

async function upload() {
  if (step.value !== "resume" && (step.value !== "key" || !saved.value)) return;
  const id = attemptId;
  const request =
    step.value === "key"
      ? { action: "startUpload" as const, email, attemptId: id, confirmationId }
      : { action: "resumeUpload" as const, email, attemptId: id };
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
    error.value = problem(cause, "syncSetup.uploadUnconfirmed");
    await refresh().catch(() => {});
  } finally {
    if (active) await close();
  }
}

async function dismissError() {
  error.value = undefined;
  await nextTick();
  (action.value?.element ?? heading.value)?.focus();
}
</script>

<template>
  <section class="settings-group sync-setup" :aria-labelledby="`${id}-status`">
    <div class="sync-setup-heading">
      <h3 :id="`${id}-status`" ref="heading" tabindex="-1">
        {{
          t(
            working
              ? "syncSetup.uploading"
              : interrupted
                ? "syncSetup.interrupted"
                : status === "published"
                  ? "syncSetup.published"
                  : status === "linked"
                    ? "syncSetup.linked"
                    : status === "pending"
                      ? "syncSetup.pending"
                      : "syncSetup.localStatus",
          )
        }}
      </h3>
      <SituateInfoButton
        v-if="interrupted"
        :label="t('syncSetup.interruptedInfo')"
        :text="t('syncSetup.interruptedHelp')"
      />
    </div>
    <p
      v-if="step === 'prepare' || (step === 'upload' && !transfer)"
      role="status"
    >
      {{ t("syncSetup.preparing") }}
    </p>
    <template v-else-if="working">
      <SituateProgress
        :label="t('syncSetup.uploadProgress')"
        :value="uploadProgress?.uploaded"
        :max="uploadProgress?.total"
        :aria-valuetext="volume"
      />
      <p v-if="volume" class="sync-setup-volume">{{ volume }}</p>
      <p>{{ t("syncSetup.uploadingHelp") }}</p>
    </template>
    <p v-else-if="status === 'published'">{{ t("syncSetup.publishedHelp") }}</p>
    <p v-else-if="status === 'linked'">{{ t("syncSetup.linkedHelp") }}</p>
    <template v-else>
      <template v-if="interrupted && uploadProgress">
        <SituateProgress
          class="paused-upload"
          :label="t('syncSetup.uploadProgress')"
          :value="uploadProgress.uploaded"
          :max="uploadProgress.total"
          :aria-valuetext="volume"
        />
        <p v-if="volume" class="sync-setup-volume">{{ volume }}</p>
      </template>
      <p
        v-if="
          !interrupted || (transfer?.state === 'attention' && transfer.capacity)
        "
      >
        {{
          t(
            interrupted
              ? "syncClose.capacity"
              : status === "local"
                ? "syncSetup.localDescription"
                : "syncSetup.pendingHelp",
          )
        }}
      </p>
      <p v-if="status === 'local'">{{ t("syncSetup.benefit") }}</p>
      <SituateButton ref="action" type="button" size="small" @click="begin">
        {{
          t(status === "local" ? "syncSetup.begin" : "syncSetup.continueSetup")
        }}
      </SituateButton>
    </template>
  </section>
  <SyncSignIn
    v-if="step === 'signIn'"
    setup
    @close="close"
    @continue="prepare"
  />
  <SituateDialog
    :open="step === 'key' || step === 'resume'"
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="close"
  >
    <template #header>
      <h2 :id="`${id}-title`" tabindex="-1" autofocus>
        {{ t(step === "key" ? "syncSetup.saveKey" : "syncSetup.resume") }}
      </h2>
    </template>
    <form :id="id" class="sync-setup-key" @submit.prevent="upload">
      <template v-if="step === 'key'">
        <p>{{ t("syncSetup.encryption") }}</p>
        <p>{{ t("syncSetup.recoveryAccess") }}</p>
        <p>{{ t("syncSetup.recoveryStorage") }}</p>
        <code>{{ key }}</code>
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
  />
</template>

<style scoped>
.sync-setup-heading {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
}
.paused-upload {
  --situate-accent-strong: var(--situate-muted);
}
.sync-setup-volume {
  color: var(--situate-muted);
  font-variant-numeric: tabular-nums;
}
.sync-setup-key {
  display: grid;
  gap: var(--situate-space-3);
}
.sync-setup-key p {
  margin: 0;
}
.sync-setup-key code {
  user-select: text;
  padding: var(--situate-space-3);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
  border: var(--situate-stroke-divider) solid var(--situate-control-line);
  overflow-wrap: anywhere;
}
.sync-setup-key label {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-block-size: var(--situate-target-min);
}
</style>
