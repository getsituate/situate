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
  localizeError,
  localizeProvidedText,
  t,
  type MessageKey,
} from "@situate/localization";
import {
  SituateButton,
  SituateCheckbox,
  SituateDialog,
  SituateField,
  SituateInput,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncRecoveryKeyValue from "./SyncRecoveryKeyValue.vue";
import SyncSignIn, { emailCodeAttrs } from "./SyncSignIn.vue";
import {
  workspaceSyncRestart,
  type RestartPreview,
  type RestartReply,
  type RestartRequest,
} from "./restart";

const props = defineProps<{ scope: string }>();
const emit = defineEmits<{ return: [] }>();
const scope = props.scope;
const id = useId();
const action = useTemplateRef<InstanceType<typeof SituateButton>>("action");
const dialogHeading = useTemplateRef<HTMLElement>("dialogHeading");
const sectionHeading = useTemplateRef<HTMLElement>("sectionHeading");

type Step =
  | "idle"
  | "review"
  | "save"
  | "upload"
  | "ready"
  | "code"
  | "replace"
  | "uncertain"
  | "rebound"
  | "retained";
type SignInIntent = "prepare" | "resumeUpload" | "resume" | "retryOriginal";

const step = ref<Step>("idle");
const signIn = ref<SignInIntent>();
const busy = ref(false);
const error = ref<MessageKey>();
const preview = ref<RestartPreview>();
const key = ref("");
const saved = ref(false);
const code = ref("");
let confirmation = "";
let email = "";
let active = true;

const title = computed(() => {
  switch (step.value) {
    case "review":
      return t("syncRestart.reviewTitle");
    case "save":
      return t("syncReplacement.saveTitle");
    case "code":
      return t("syncRestart.verifyTitle");
    case "replace":
      return t("syncRestart.replaceTitle");
    default:
      return undefined;
  }
});

const call = (request: RestartRequest) => workspaceSyncRestart(scope, request);

function clearSecrets() {
  key.value = "";
  saved.value = false;
  code.value = "";
  confirmation = "";
}

function cancelPreview() {
  void call({ action: "cancelPreview" }).catch(() => {});
}

onBeforeUnmount(() => {
  active = false;
  clearSecrets();
  if (!busy.value && title.value) cancelPreview();
});

async function focusStep() {
  await nextTick();
  if (active && !error.value && !signIn.value && step.value === "idle") {
    emit("return");
    return;
  }
  if (active && !error.value && !signIn.value)
    (
      dialogHeading.value ??
      action.value?.element ??
      sectionHeading.value
    )?.focus();
}

function accept(reply: RestartReply) {
  switch (reply.kind) {
    case "preview":
      preview.value = reply;
      step.value = "review";
      break;
    case "recoveryKey":
      key.value = reply.key;
      confirmation = reply.confirmation;
      step.value = "save";
      break;
    case "resumeUpload":
      step.value = "upload";
      break;
    case "readyForCode":
      step.value = "ready";
      break;
    case "codeRequested":
      step.value = "code";
      break;
    case "readyToReplace":
      confirmation = reply.confirmation;
      step.value = "replace";
      break;
    case "cutoverUnconfirmed":
      step.value = "uncertain";
      error.value = "syncRestart.resultUnconfirmed";
      break;
    case "rebound":
    case "originalRetained":
      preview.value = undefined;
      clearSecrets();
      email = "";
      step.value = reply.kind === "rebound" ? "rebound" : "retained";
      break;
  }
}

async function run(
  request: RestartRequest,
  outcomes: RestartReply["kind"][],
  failure: MessageKey,
  recovery?: Step,
) {
  if (busy.value) return;
  busy.value = true;
  try {
    const reply = await call(request);
    if (!active) {
      if (
        reply.kind === "preview" ||
        reply.kind === "recoveryKey" ||
        reply.kind === "readyToReplace"
      )
        cancelPreview();
      return;
    }
    if (!outcomes.includes(reply.kind)) throw new Error();
    accept(reply);
  } catch {
    if (!active) return;
    if (recovery) step.value = recovery;
    error.value = failure;
  } finally {
    busy.value = false;
    void focusStep();
  }
}

const cutoverOutcomes = [
  "rebound",
  "originalRetained",
  "cutoverUnconfirmed",
] satisfies RestartReply["kind"][];

const canBegin = computed(
  () => step.value === "idle" && !busy.value && !error.value,
);
defineExpose({ begin, canBegin });
function begin() {
  if (!canBegin.value && step.value !== "retained") return;
  void run({ action: "preview" }, ["preview"], "syncRestart.previewFailed");
}

function close() {
  if (busy.value) return;
  const previous = step.value;
  const signingIn = !!signIn.value;
  signIn.value = undefined;
  if (signingIn && previous !== "review") {
    void focusStep();
    return;
  }
  clearSecrets();
  cancelPreview();
  if (previous === "code" || previous === "replace") step.value = "ready";
  else {
    step.value = "idle";
    preview.value = undefined;
    email = "";
  }
  void focusStep();
}

function continueWith(address: string) {
  const intent = signIn.value;
  signIn.value = undefined;
  email = address;
  if (intent === "prepare" && preview.value) {
    void run(
      { action: "prepare", email, preview: preview.value.preview },
      ["recoveryKey", "resumeUpload", "cutoverUnconfirmed"],
      "syncRestart.prepareFailed",
    );
  } else if (intent === "resumeUpload") {
    void run(
      { action: "resume", email },
      ["readyForCode", ...cutoverOutcomes],
      "syncRestart.uploadUnconfirmed",
    );
  } else if (intent === "resume" || intent === "retryOriginal") {
    void run(
      { action: intent, email },
      intent === "resume"
        ? ["readyForCode", ...cutoverOutcomes]
        : cutoverOutcomes,
      "syncRestart.resultUnconfirmed",
    );
  }
}

function upload() {
  if (busy.value || step.value !== "save" || !saved.value || !confirmation)
    return;
  const request = { action: "confirmSaved", email, confirmation } as const;
  clearSecrets();
  step.value = "upload";
  void run(request, ["readyForCode"], "syncRestart.uploadUnconfirmed");
}

function sendCode() {
  void run(
    { action: "sendCode", email },
    ["codeRequested"],
    "syncRestart.codeUnavailable",
  );
}

function verifyCode() {
  if (busy.value || step.value !== "code" || !/^[0-9]{6}$/.test(code.value))
    return;
  const request = { action: "verifyCode", email, code: code.value } as const;
  code.value = "";
  void run(request, ["readyToReplace"], "syncRestart.codeUnverified");
}

function replace() {
  if (busy.value || step.value !== "replace" || !confirmation) return;
  const request = {
    action: "confirmReplacement",
    email,
    confirmation,
  } as const;
  clearSecrets();
  void run(
    request,
    cutoverOutcomes,
    "syncRestart.resultUnconfirmed",
    "uncertain",
  );
}
</script>

<template>
  <section
    v-if="step !== 'idle' || busy"
    class="settings-group sync-utility"
    :aria-labelledby="`${id}-section`"
  >
    <header class="sync-utility-heading">
      <h3 :id="`${id}-section`" ref="sectionHeading" tabindex="-1">
        {{ t("syncRestart.heading") }}
      </h3>
      <slot name="help" />
    </header>
    <template v-if="step === 'uncertain'">
      <p class="sync-utility-state" role="status">
        {{ t("syncRestart.pendingHelp") }}
      </p>
      <div class="restart-actions">
        <SituateButton
          ref="action"
          type="button"
          size="small"
          :disabled="busy || !!signIn"
          @click="signIn = 'resume'"
          >{{ t("syncRestart.checkResult") }}</SituateButton
        >
        <SituateButton
          variant="secondary"
          type="button"
          size="small"
          :disabled="busy || !!signIn"
          @click="signIn = 'retryOriginal'"
          >{{ t("syncRestart.retryOriginal") }}</SituateButton
        >
      </div>
    </template>
    <template v-else-if="step === 'upload'">
      <p class="sync-utility-state" role="status">
        {{ t(busy ? "syncRestart.uploading" : "syncRestart.uploadPaused") }}
      </p>
      <div v-if="!busy" class="restart-actions">
        <SituateButton
          ref="action"
          type="button"
          size="small"
          :disabled="!!signIn"
          @click="signIn = 'resumeUpload'"
          >{{ t("syncSetup.resume") }}</SituateButton
        >
        <SituateButton
          variant="secondary"
          type="button"
          size="small"
          :disabled="!!signIn"
          @click="close"
          >{{ t("workspace.close") }}</SituateButton
        >
      </div>
    </template>
    <template v-else-if="step === 'ready'">
      <p class="sync-utility-state" role="status">
        {{ t("syncRestart.uploadReady") }}
      </p>
      <div class="restart-actions">
        <SituateButton
          ref="action"
          type="button"
          size="small"
          :disabled="busy"
          @click="sendCode"
          >{{ t("syncRestart.sendCode") }}</SituateButton
        >
        <SituateButton
          variant="secondary"
          type="button"
          size="small"
          :disabled="busy"
          @click="close"
          >{{ t("workspace.close") }}</SituateButton
        >
      </div>
    </template>
    <p v-else-if="step === 'rebound'" class="sync-utility-state" role="status">
      {{ t("syncRestart.rebound") }}
    </p>
    <template v-else-if="step === 'retained'">
      <p class="sync-utility-state" role="status">
        {{ t("syncRestart.originalRetained") }}
      </p>
      <SituateButton
        ref="action"
        type="button"
        size="small"
        variant="secondary"
        :disabled="busy || !!title || !!signIn"
        @click="begin"
        >{{ t("syncRestart.action") }}</SituateButton
      >
    </template>
    <p
      v-if="busy && step !== 'upload' && !title"
      class="sync-utility-state"
      role="status"
    >
      {{ t("workspace.working") }}
    </p>
  </section>

  <SyncSignIn
    v-if="signIn"
    setup
    :scope="scope"
    @close="close"
    @continue="continueWith"
  />
  <SituateDialog
    v-if="title && !signIn && !error"
    open
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="close"
  >
    <template #header>
      <h2 :id="`${id}-title`" ref="dialogHeading" tabindex="-1">
        {{ title }}
      </h2>
    </template>
    <template v-if="step === 'review' && preview">
      <dl class="restart-folder">
        <dt>{{ t("syncRestart.folder") }}</dt>
        <dd data-localization-content="user">
          {{ localizeProvidedText(preview.folder) }}
        </dd>
      </dl>
      <p>{{ t("syncRestart.contents") }}</p>
      <p>{{ t("syncRestart.otherDevices") }}</p>
    </template>
    <form
      v-else-if="step === 'save'"
      :id="id"
      class="restart-key"
      @submit.prevent="upload"
    >
      <p>{{ t("syncReplacement.saveHelp") }}</p>
      <SyncRecoveryKeyValue :value="key" />
      <label :for="`${id}-saved`">
        <SituateCheckbox :id="`${id}-saved`" v-model="saved" required />
        {{ t("syncSetup.saved") }}
      </label>
    </form>
    <form v-else-if="step === 'code'" :id="id" @submit.prevent="verifyCode">
      <SituateField
        :label="t('syncPilot.code')"
        :help="t('syncRestart.codeHelp')"
        v-slot="{ controlAttrs }"
      >
        <SituateInput
          v-bind="{ ...controlAttrs, ...emailCodeAttrs }"
          v-model="code"
          :readonly="busy"
          required
        />
      </SituateField>
    </form>
    <template v-else-if="step === 'replace'">
      <p>{{ t("syncRestart.replaceHelp") }}</p>
      <dl v-if="preview" class="restart-folder">
        <dt>{{ t("syncRestart.folder") }}</dt>
        <dd data-localization-content="user">
          {{ localizeProvidedText(preview.folder) }}
        </dd>
      </dl>
    </template>
    <p v-if="busy" role="status">{{ t("workspace.working") }}</p>
    <template #actions>
      <SituateButton
        variant="secondary"
        type="button"
        :disabled="busy"
        @click="close"
        >{{ t("navigation.cancel") }}</SituateButton
      >
      <SituateButton
        v-if="step === 'review'"
        type="button"
        :disabled="busy"
        @click="signIn = 'prepare'"
        >{{ t("syncPilot.continue") }}</SituateButton
      >
      <SituateButton
        v-else-if="step === 'save'"
        type="submit"
        :form="id"
        :disabled="busy || !saved"
        >{{ t("syncSetup.startUpload") }}</SituateButton
      >
      <SituateButton
        v-else-if="step === 'code'"
        type="submit"
        :form="id"
        :disabled="busy"
        >{{ t("syncPilot.verify") }}</SituateButton
      >
      <SituateButton
        v-else-if="step === 'replace'"
        type="button"
        :disabled="busy"
        @click="replace"
        >{{ t("syncRestart.replace") }}</SituateButton
      >
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="
      error = undefined;
      focusStep();
    "
  />
</template>

<style scoped>
.restart-actions,
.restart-key label {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2);
}
.restart-folder dd {
  margin: 0;
  overflow-wrap: anywhere;
}
.restart-key {
  display: grid;
  gap: var(--situate-space-3);
}
.restart-key p {
  margin: 0;
}
.restart-key label {
  min-block-size: var(--situate-target-min);
}
</style>
