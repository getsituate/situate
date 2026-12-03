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
import {
  SituateButton,
  SituateDialog,
  SituateField,
  SituateInput,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncAccountDeletion from "./SyncAccountDeletion.vue";
import type { RestoreAccount } from "./restore";
import { syncAccount } from "./pilot";

type Step = "email" | "verify" | "create" | "account" | "signOut";
const props = defineProps<{ setup?: boolean; accountDeletion?: boolean }>();
const emit = defineEmits<{
  close: [];
  continue: [email: string];
  download: [account: RestoreAccount];
}>();
const id = useId();
const heading = useTemplateRef<HTMLElement>("heading");
const field = useTemplateRef<InstanceType<typeof SituateInput>>("field");
const attemptId = crypto.randomUUID();
const step = ref<Step>("email");
const deleting = ref(false);
const deleteButton =
  useTemplateRef<InstanceType<typeof SituateButton>>("deleteButton");
async function closeDeletion() {
  deleting.value = false;
  await nextTick();
  deleteButton.value?.focus();
}
const email = ref("");
const code = ref("");
const busy = ref(false);
const leaving = ref(false);
const finishing = computed(
  () =>
    leaving.value ||
    (busy.value && (step.value === "create" || step.value === "signOut")),
);
const error = ref<MessageKey>();
const fieldError = ref<MessageKey>();
let closeAfterError = false;
let flowActive = false;
let attempt = 0;
let challengeId = "";
const titles = computed(() => ({
  email: t("syncPilot.signIn"),
  verify: t("syncPilot.checkEmail"),
  create: t("syncPilot.createTitle"),
  account: t("syncPilot.account"),
  signOut: t("syncPilot.signOut"),
}));

async function show(next: Step) {
  step.value = next;
  code.value = "";
  fieldError.value = undefined;
  if (next !== "verify" && next !== "create") challengeId = "";
  await nextTick();
  heading.value?.focus();
}

async function cancelFlow() {
  if (!flowActive) return;
  flowActive = false;
  const reply = await syncAccount({ action: "cancel", attemptId });
  if (reply.kind !== "cancelled") throw new Error();
}

onBeforeUnmount(() => {
  attempt++;
  void cancelFlow().catch(() => {});
});

async function leave(destination: "close" | "email") {
  if (finishing.value) return;
  const current = ++attempt;
  leaving.value = true;
  try {
    await cancelFlow();
  } catch {
    if (current !== attempt) return;
    closeAfterError = destination === "close";
    error.value = "syncPilot.cancellationUnconfirmed";
  } finally {
    if (current === attempt) {
      busy.value = false;
      leaving.value = false;
      if (destination === "close" && !error.value) emit("close");
      else await show("email");
    }
  }
}

function dismissError() {
  error.value = undefined;
  if (closeAfterError) emit("close");
}

async function submit(event: SubmitEvent) {
  if (busy.value || leaving.value) return;
  const current = ++attempt;
  const from = step.value;
  busy.value = true;
  fieldError.value = undefined;
  email.value = email.value.trim();
  try {
    switch (from) {
      case "email": {
        if (event.submitter?.getAttribute("value") === "saved") {
          const session = await syncAccount({
            action: "session",
            email: email.value,
          });
          if (current !== attempt) return;
          if (session.kind !== "session") throw new Error();
          if (session.hasSavedSession) await show("account");
          else error.value = "syncPilot.noSavedSession";
          break;
        }
        flowActive = true;
        const reply = await syncAccount({
          action: "requestCode",
          email: email.value,
          attemptId,
        });
        if (current !== attempt) return;
        if (reply.kind !== "codeSent") throw new Error();
        challengeId = reply.challengeId;
        await show("verify");
        break;
      }
      case "verify": {
        const reply = await syncAccount({
          action: "verifyCode",
          email: email.value,
          challengeId,
          code: code.value,
        });
        if (current !== attempt) return;
        if (reply.kind === "creationRequired") await show("create");
        else if (reply.kind === "signedIn") {
          flowActive = false;
          await show("account");
        } else throw new Error();
        break;
      }
      case "create": {
        const reply = await syncAccount({
          action: "confirmCreation",
          email: email.value,
          challengeId,
        });
        if (current !== attempt) return;
        if (reply.kind !== "signedIn") throw new Error();
        flowActive = false;
        await show("account");
        break;
      }
      case "signOut": {
        const reply = await syncAccount({
          action: "signOutAll",
          email: email.value,
        });
        if (current !== attempt) return;
        if (reply.kind !== "signedOutAll") throw new Error();
        if (reply.credentialCleanupPending) {
          closeAfterError = true;
          error.value = "syncPilot.signedOutCleanupPending";
          await show("email");
        } else emit("close");
        break;
      }
    }
  } catch (cause) {
    if (current !== attempt) return;
    const failure = cause as {
      reason?: unknown;
      credentialCleanupPending?: unknown;
    } | null;
    const reason = failure?.reason;
    if (reason === "cancelled" || reason === "expired") {
      flowActive = false;
      await show("email");
      error.value = "syncPilot.newCodeRequired";
    } else if (from === "create") {
      await show("email");
      error.value = "syncPilot.creationUnconfirmed";
    } else if (from === "signOut") {
      if (reason === "sessionExpired") {
        await show("email");
        error.value =
          failure?.credentialCleanupPending === true
            ? "syncPilot.expiredCleanupPending"
            : "syncPilot.signInAgain";
      } else error.value = "syncPilot.signOutUnconfirmed";
    } else if (reason === "throttled") {
      error.value = "syncPilot.tooManyAttempts";
    } else if (
      (from === "verify" && reason === "rejected") ||
      (from === "email" && reason === "invalidInput")
    ) {
      fieldError.value =
        from === "verify"
          ? "syncPilot.codeRejected"
          : "syncPilot.emailRejected";
      await nextTick();
      field.value?.focus();
    } else {
      error.value =
        from === "email"
          ? "syncPilot.couldNotContinue"
          : "syncPilot.verificationUnconfirmed";
    }
  } finally {
    if (current === attempt) busy.value = false;
  }
}
</script>

<template>
  <SyncAccountDeletion
    v-if="deleting"
    :email="email"
    :can-download="!!accountDeletion"
    @close="closeDeletion"
    @deleted="emit('close')"
    @download="emit('download', $event)"
  />
  <SituateDialog
    v-else
    :open="true"
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="leave('close')"
  >
    <template #header>
      <h2 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{ titles[step] }}
      </h2>
    </template>
    <form :id="id" class="sync-sign-in" @submit.prevent="submit">
      <SituateField
        v-if="step === 'email'"
        :label="t('syncPilot.email')"
        :help="t('syncPilot.testEmailOnly')"
        :error="fieldError ? localizeError(fieldError) : undefined"
        announce
        v-slot="{ controlAttrs }"
      >
        <SituateInput
          v-bind="controlAttrs"
          ref="field"
          v-model="email"
          type="email"
          required
          autocomplete="off"
          :readonly="busy"
          autofocus
          @update:model-value="fieldError = undefined"
        />
      </SituateField>
      <SituateField
        v-else-if="step === 'verify'"
        :label="t('syncPilot.code')"
        :help="t('syncPilot.codeHelp', { email })"
        :error="fieldError ? localizeError(fieldError) : undefined"
        announce
        v-slot="{ controlAttrs }"
      >
        <SituateInput
          v-bind="controlAttrs"
          ref="field"
          v-model="code"
          required
          inputmode="numeric"
          autocomplete="one-time-code"
          pattern="[0-9]{6}"
          :readonly="busy"
          @update:model-value="fieldError = undefined"
        />
      </SituateField>
      <p v-else-if="step === 'create'">
        {{ t("syncPilot.createHelp", { email }) }}
      </p>
      <template v-else-if="step === 'account'">
        <p>{{ t("syncPilot.sessionSaved", { email }) }}</p>
        <template v-if="!props.setup">
          <p>{{ t("syncPilot.accountOnly") }}</p>
          <SituateButton
            type="button"
            variant="secondary"
            @click="show('signOut')"
          >
            {{ t("syncPilot.signOut") }}
          </SituateButton>
          <SituateButton
            v-if="accountDeletion"
            ref="deleteButton"
            type="button"
            variant="secondary"
            :disabled="busy || leaving"
            @click="deleting = true"
            >{{ t("syncDeletion.action") }}</SituateButton
          >
        </template>
      </template>
      <p v-else>{{ t("syncPilot.signOutHelp", { email }) }}</p>
    </form>
    <p v-if="busy || leaving" role="status">{{ t("workspace.working") }}</p>
    <template #actions>
      <SituateButton
        v-if="step === 'verify' || step === 'create' || step === 'signOut'"
        variant="secondary"
        :disabled="finishing"
        @click="step === 'signOut' ? show('account') : leave('email')"
      >
        {{ t("workspace.back") }}
      </SituateButton>
      <SituateButton
        variant="secondary"
        :disabled="finishing"
        @click="leave('close')"
      >
        {{ t("workspace.close") }}
      </SituateButton>
      <SituateButton
        v-if="step === 'account' && props.setup"
        type="button"
        :disabled="busy || leaving"
        @click="emit('continue', email)"
      >
        {{ t("syncPilot.continue") }}
      </SituateButton>
      <SituateButton
        v-if="step !== 'account'"
        :form="id"
        type="submit"
        :disabled="busy || leaving"
      >
        {{
          t(
            step === "email"
              ? "syncPilot.sendCode"
              : step === "verify"
                ? "syncPilot.verify"
                : step === "create"
                  ? "syncPilot.create"
                  : "syncPilot.signOut",
          )
        }}
      </SituateButton>
      <SituateButton
        v-if="step === 'email'"
        :form="id"
        type="submit"
        value="saved"
        variant="secondary"
        :disabled="busy || leaving"
      >
        {{ t("syncPilot.useSavedSession") }}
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
.sync-sign-in {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-2);
}
.sync-sign-in p {
  margin: 0;
}
.sync-sign-in :deep(:is(.situate-field, .situate-input)) {
  inline-size: 100%;
}
</style>
