<script lang="ts">
import type { InputHTMLAttributes } from "vue";

export const emailCodeAttrs = {
  type: "text",
  inputmode: "numeric",
  autocomplete: "one-time-code",
  pattern: "[0-9]{6}",
} satisfies InputHTMLAttributes;
</script>

<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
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
  SituateIcon,
  SituateIconButton,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";

import { savedSignIns, syncAccount } from "./pilot";
import { useCodeWait } from "./useCodeWait";

type Step = "accounts" | "email" | "verify" | "create";
const props = defineProps<{
  setup?: boolean;
  scope?: string;
  choose?: boolean;
  lookupOnly?: boolean;
  reauthenticate?: string;
}>();
const emit = defineEmits<{
  close: [];
  continue: [email: string];
}>();
const id = useId();
const heading = useTemplateRef<HTMLElement>("heading");
const field = useTemplateRef<InstanceType<typeof SituateInput>>("field");
const attemptId = crypto.randomUUID();
const step = ref<Step>("accounts");
const checkingAccounts = ref(true);
const savedAccounts = ref<string[]>([]);
const accountCheckFailed = ref(false);
const help = ref(false);
const email = ref(props.reauthenticate ?? "");
const code = ref("");
const busy = ref(false);
const leaving = ref(false);
const finishing = computed(
  () => leaving.value || (busy.value && step.value === "create"),
);
const error = ref<MessageKey>();
const codeWait = useCodeWait();
const fieldError = ref<MessageKey>();
let closeAfterError = false;
let flowActive = false;
let attempt = 0;
let challengeId = "";
const titles = computed(() => ({
  accounts: t("syncPilot.chooseAccount"),
  email: t(
    props.reauthenticate ? "syncPilot.signInWithNewCode" : "syncPilot.signIn",
  ),
  verify: t("syncPilot.checkEmail"),
  create: t("syncPilot.createTitle"),
}));

async function show(next: Step) {
  step.value = next;
  code.value = "";
  fieldError.value = undefined;
  if (next !== "verify" && next !== "create") challengeId = "";
  await nextTick();
  if (field.value) field.value.focus();
  else heading.value?.focus();
}

function complete(address: string) {
  flowActive = false;
  emit("continue", address);
}

async function discoverAccounts() {
  const current = ++attempt;
  checkingAccounts.value = true;
  accountCheckFailed.value = false;
  try {
    const emails = await savedSignIns(props.scope);
    if (current !== attempt) return;
    savedAccounts.value = emails;
    const [only] = emails;
    if (only && emails.length === 1 && !props.choose) {
      complete(only);
    } else if (emails.length) {
      await show("accounts");
    } else if (props.lookupOnly) {
      emit("close");
    } else {
      await show("email");
    }
  } catch {
    if (current !== attempt) return;
    error.value = "syncPilot.couldNotCheckAccounts";
    accountCheckFailed.value = true;
  } finally {
    if (current === attempt) checkingAccounts.value = false;
  }
}

onMounted(() => {
  if (!props.setup) {
    checkingAccounts.value = false;
    void show("email");
  } else void discoverAccounts();
});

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
  codeWait.clear();
  error.value = undefined;
  if (closeAfterError) emit("close");
}

async function submit() {
  if (busy.value || leaving.value) return;
  const current = ++attempt;
  const from = step.value;
  busy.value = true;
  fieldError.value = undefined;
  email.value = email.value.trim();
  try {
    switch (from) {
      case "accounts":
        return;
      case "email": {
        if (!props.reauthenticate) {
          const session = await syncAccount({
            action: "session",
            email: email.value,
          });
          if (current !== attempt) return;
          if (session.kind !== "session") throw new Error();
          if (session.hasSavedSession) {
            complete(email.value);
            break;
          }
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
        else if (reply.kind === "signedIn") complete(email.value);
        else throw new Error();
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
        complete(email.value);
        break;
      }
    }
  } catch (cause) {
    if (current !== attempt) return;
    const reason = (cause as { reason?: unknown } | null)?.reason;
    if (reason === "notConfigured") {
      flowActive = false;
      error.value = "syncPilot.serviceNotConfigured";
    } else if (reason === "cancelled" || reason === "expired") {
      flowActive = false;
      await show("email");
      error.value = "syncPilot.newCodeRequired";
    } else if (from === "create") {
      await show("email");
      error.value = "syncPilot.creationUnconfirmed";
    } else if (from === "email" && reason === "rejected") {
      error.value = "syncPilot.emailNotAllowed";
    } else if (from === "email" && reason === "throttled") {
      codeWait.start(cause);
      error.value = "syncPilot.waitForCode";
    } else if (from === "verify" && reason === "rejected") {
      fieldError.value = "syncPilot.codeRejected";
      await nextTick();
      field.value?.focus();
    } else if (from === "email") {
      error.value = flowActive
        ? "syncPilot.deliveryUnconfirmed"
        : "syncPilot.couldNotContinue";
    } else {
      error.value = "syncPilot.verificationUnconfirmed";
    }
  } finally {
    if (current === attempt) busy.value = false;
  }
}
</script>

<template>
  <SituateDialog
    :open="true"
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="leave('close')"
  >
    <template #header>
      <h2 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{ titles[step] }}
      </h2>
      <SituateIconButton
        v-if="!setup || step === 'accounts'"
        icon="close"
        :label="t('workspace.close')"
        :disabled="finishing"
        @click="leave('close')"
      />
    </template>
    <form :id="id" class="sync-sign-in" @submit.prevent="submit()">
      <div
        v-if="step === 'accounts' && !checkingAccounts && !accountCheckFailed"
        class="sync-choices"
      >
        <ul role="list">
          <li v-for="address in savedAccounts" :key="address">
            <SituateButton
              class="sync-choice"
              variant="plain"
              @click="complete(address)"
            >
              <SituateIcon name="account" />
              <bdi data-localization-content="user">{{ address }}</bdi>
              <SituateIcon class="sync-next" name="chevron" />
            </SituateButton>
          </li>
        </ul>
        <SituateButton
          class="sync-choice sync-add"
          variant="plain"
          :disabled="busy || leaving"
          @click="show('email')"
        >
          <SituateIcon name="plus" />{{ t("syncConnection.addAccount") }}
        </SituateButton>
      </div>
      <p v-else-if="step === 'email' && reauthenticate">
        <bdi data-localization-content="user">{{ email }}</bdi>
      </p>
      <SituateField
        v-else-if="step === 'email'"
        :label="t('syncPilot.email')"
        :help="setup ? t('syncPilot.emailHelp') : undefined"
        v-slot="{ controlAttrs }"
      >
        <SituateInput
          v-bind="controlAttrs"
          ref="field"
          v-model="email"
          required
          inputmode="email"
          autocomplete="off"
          :readonly="busy"
          autofocus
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
          v-bind="{ ...controlAttrs, ...emailCodeAttrs }"
          ref="field"
          v-model="code"
          required
          :readonly="busy"
          @update:model-value="fieldError = undefined"
        />
      </SituateField>
      <p v-else-if="step === 'create'">
        {{ t("syncPilot.createHelp", { email }) }}
      </p>
    </form>
    <SituateButton
      v-if="step === 'email' || step === 'verify'"
      size="small"
      variant="ghost"
      :disabled="busy || leaving"
      @click="help = true"
      >{{ t("syncPilot.noInbox") }}</SituateButton
    >
    <p v-if="busy || leaving || checkingAccounts" role="status">
      {{ t("workspace.working") }}
    </p>
    <template v-if="step !== 'accounts' || accountCheckFailed" #actions>
      <SituateButton
        v-if="step === 'accounts'"
        type="button"
        @click="discoverAccounts"
        >{{ t("syncExchange.checkAgain") }}</SituateButton
      >
      <SituateButton
        v-if="step === 'verify' || step === 'create'"
        variant="secondary"
        size="small"
        :disabled="finishing"
        @click="leave('email')"
        >{{ t("workspace.back") }}</SituateButton
      >
      <SituateButton
        v-if="step !== 'accounts' && (setup || step === 'email')"
        variant="secondary"
        size="small"
        :disabled="finishing"
        @click="leave('close')"
      >
        {{ t(setup ? "workspace.close" : "navigation.cancel") }}
      </SituateButton>
      <SituateButton
        v-if="step !== 'accounts'"
        size="small"
        :form="id"
        type="submit"
        :disabled="busy || leaving"
      >
        {{
          step === "email"
            ? t(setup ? "syncPilot.signInAction" : "syncPilot.sendCode")
            : t(step === "verify" ? "syncPilot.verify" : "syncPilot.create")
        }}
      </SituateButton>
    </template>
  </SituateDialog>
  <SituateDialog
    v-if="help"
    open
    :aria-labelledby="`${id}-help`"
    @cancel.prevent="help = false"
  >
    <template #header
      ><h2 :id="`${id}-help`">{{ t("syncPilot.recoverTitle") }}</h2></template
    >
    <p>{{ t("syncPilot.contactSupport") }}</p>
    <p>{{ t("syncPilot.supportLimits") }}</p>
    <template #actions
      ><SituateButton size="small" autofocus @click="help = false">{{
        t("workspace.close")
      }}</SituateButton></template
    >
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :timer="codeWait.ticking.value"
    :message="codeWait.message.value ?? (error ? localizeError(error) : '')"
    @dismiss="dismissError"
  />
</template>

<style scoped>
.sync-sign-in {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  overflow-wrap: anywhere;
  justify-items: start;
  gap: var(--situate-space-2);
}
.sync-choices {
  inline-size: 100%;
}
.sync-choices ul {
  margin: 0;
  padding: 0;
  list-style: none;
}
.sync-choices li {
  border-block-end: 1px solid var(--situate-line);
}
.sync-choice {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-3);
  inline-size: 100%;
  min-block-size: var(--situate-target-min);
  padding: var(--situate-space-4) var(--situate-space-2);
  background: transparent;
  border: none;
  border-radius: var(--situate-radius-small);
  color: var(--situate-ink);
  text-align: start;
  font: inherit;
  font-weight: var(--situate-weight-emphasis);
  overflow-wrap: anywhere;
  cursor: pointer;
}
.sync-choice:hover {
  background: var(--situate-paper);
}
.sync-choice:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
.sync-next {
  color: var(--situate-muted);
  rotate: -90deg;
}
.sync-add {
  font-size: var(--situate-text-small);
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.sync-sign-in p {
  margin: 0;
}
.sync-sign-in :deep(:is(.situate-field, .situate-input)) {
  inline-size: 100%;
}
</style>
