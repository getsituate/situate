<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from "vue";
import {
  SituateButton,
  SituateDialog,
  SituateIcon,
  SituateIconButton,
  SituateInput,
} from "../ui";
import type { Workspace } from "../workspaces/api";
import copy from "../localization/en.synchronization.json";
import SyncCodeForm from "./SyncCodeForm.vue";
import SyncRecoveryKey from "./SyncRecoveryKey.vue";
import SyncSignInHelp from "./SyncSignInHelp.vue";
import SyncUploadProgress from "./SyncUploadProgress.vue";
import { signedInAccounts } from "./sessions";
import SyncWorkspaceAccess from "./SyncWorkspaceAccess.vue";
import {
  matchesLocalCopy,
  syncedWorkspaces,
  type SyncAction,
  type SyncPage,
  type SyncStore,
} from "./model";

const props = defineProps<{
  workspace?: Workspace;
  store: SyncStore;
  page: SyncPage;
}>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const titleId = useId();
const formId = useId();
const fieldId = useId();
const title = ref<HTMLHeadingElement>();
const emailInput = ref<InstanceType<typeof SituateInput>>();
const email = ref("");
const step = computed(() => props.page.step);
const open = computed(
  () =>
    ![
      "overview",
      "conflicts",
      "account-settings",
      "reauthenticate",
      "delete-account-code",
    ].includes(step.value),
);
const canGoBack = computed(
  () =>
    props.page.intent !== "replace" &&
    !["restart-upload", "restart-code", "restart-replace"].includes(
      step.value,
    ) &&
    (step.value !== "sign-in" ||
      (signedInAccounts(props.store).length > 0 &&
        props.page.intent !== "resume" &&
        props.page.intent !== "account")),
);
const reconnecting = computed(
  () => props.page.intent === "reconnect" || props.page.intent === "restart",
);
const item = computed(() =>
  props.store.remotes.find(({ id }) => id === props.page.remoteId),
);
const matching = computed(() =>
  syncedWorkspaces(props.store, props.page.account).filter(
    (remote) => props.workspace && matchesLocalCopy(remote, props.workspace.id),
  ),
);
const keyStep = computed(() => step.value === "next" && !reconnecting.value);
const settingUpAgain = computed(
  () =>
    props.page.intent === "setup" &&
    props.workspace &&
    props.store.unavailableBindings[props.workspace.id]?.localOnly,
);
const primary = computed(() => {
  if (step.value === "sign-in") return copy.sendCode;
  if (step.value === "verify") return "Verify code";
  if (step.value === "restart-key") return copy.restartUploadAction;
  if (step.value === "restart-code") return copy.verifyCode;
  if (keyStep.value)
    return props.page.intent === "replace"
      ? copy.replaceRecoveryKey
      : copy.startSynchronization;
  return null;
});
const heading = computed(() => {
  switch (step.value) {
    case "sign-in":
      return "Sign in to Situate";
    case "verify":
      return "Check your email";
    case "create-account":
      return "Create a Situate account";
    case "account":
      return "Choose an account";
    case "match-copy":
      return "Choose a synced workspace";
    case "recovery-options":
      return copy.workspaceRecoveryTitle;
    case "restart-confirm":
      return copy.restartSyncTitle;
    case "restart-key":
      return copy.saveRecoveryKey;
    case "restart-upload":
      return copy.restartUploadTitle;
    case "restart-code":
      return copy.restartVerifyTitle;
    case "restart-replace":
      return copy.restartReplaceTitle;
    default:
      return keyStep.value ? copy.saveRecoveryKey : "Reconnect local copy";
  }
});

watch(
  step,
  async (value) => {
    if (value === "sign-in") email.value = props.page.email ?? "";
    if (!open.value) return;
    await nextTick();
    if (value === "sign-in") emailInput.value?.focus();
    else title.value?.focus();
  },
  { immediate: true },
);

function dismiss() {
  emit("action", { type: "cancel-setup" });
}
</script>

<template>
  <SituateDialog
    :open="open"
    :aria-labelledby="titleId"
    @cancel.prevent="dismiss"
  >
    <template #header>
      <h2
        :id="titleId"
        ref="title"
        tabindex="-1"
        :autofocus="step !== 'sign-in'"
      >
        {{ heading }}
      </h2>
      <SituateIconButton
        icon="close"
        :label="
          page.intent === 'replace'
            ? copy.closeRecoveryKeyDialog
            : page.intent === 'account'
              ? copy.closeSignIn
              : 'Close setup'
        "
        @click="dismiss"
      />
    </template>

    <template v-if="open">
      <form
        v-if="step === 'sign-in'"
        :id="formId"
        class="setup-form"
        @submit.prevent="emit('action', { type: 'request-code', email })"
      >
        <label :for="fieldId">Email address</label>
        <SituateInput
          :id="fieldId"
          ref="emailInput"
          v-model="email"
          type="email"
          required
          autofocus
          autocomplete="off"
          :readonly="page.intent === 'resume'"
        />
      </form>
      <template v-else-if="step === 'account'">
        <ul class="setup-accounts" role="list">
          <li v-for="address in signedInAccounts(store)" :key="address">
            <SituateButton
              class="setup-choice"
              variant="plain"
              @click="
                emit('action', { type: 'choose-account', email: address })
              "
            >
              <SituateIcon name="account" />
              <bdi>{{ address }}</bdi>
              <SituateIcon class="setup-next" name="chevron" />
            </SituateButton>
          </li>
        </ul>
        <SituateButton
          class="setup-choice setup-add"
          variant="plain"
          @click="emit('action', { type: 'add-account' })"
        >
          <SituateIcon name="plus" />{{ copy.addSignIn }}
        </SituateButton>
      </template>
      <SyncCodeForm
        v-else-if="step === 'verify'"
        :id="formId"
        :email="page.email"
        :focus-on-mount="page.intent === 'account'"
        @verify="emit('action', { type: 'verify-code', code: $event })"
      />
      <p v-else-if="step === 'create-account'">
        Create an account for {{ page.email }}?
      </p>
      <template v-else-if="keyStep && workspace">
        <div v-if="settingUpAgain" data-dialog-help>
          <p>
            {{ copy.setUpAgainSource.replace("{folder}", workspace.display) }}
          </p>
          <p>
            {{
              copy.setUpAgainAccount.replace("{account}", page.account ?? "")
            }}
          </p>
          <p>{{ copy.setUpAgainEffect }}</p>
        </div>
        <p v-else data-dialog-help>
          {{ page.intent === "replace" ? workspace.name : page.account }}
        </p>
        <SyncRecoveryKey
          :form="formId"
          :version="page.replacementKey ?? store.nextKey"
          :replacing="page.intent === 'replace'"
          @saved="emit('action', { type: 'key-saved' })"
        />
      </template>
      <template v-else-if="step === 'match-copy'">
        <p v-if="!matching.length">
          No synced workspace matches this local copy on {{ page.account }}.
        </p>
        <SituateButton
          v-for="entry in matching"
          :key="entry.id"
          variant="secondary"
          size="small"
          @click="emit('action', { type: 'choose-workspace', id: entry.id })"
          >{{ entry.name }}</SituateButton
        >
      </template>
      <template v-else-if="step === 'restart-upload' && page.restart">
        <p>{{ copy.restartUploadBody }}</p>
        <SyncUploadProgress :progress="page.restart.upload" />
      </template>
      <template
        v-else-if="step === 'restart-code' && page.restart?.verification"
      >
        <p>{{ copy.restartVerifyExpiry }}</p>
        <SyncCodeForm
          :id="formId"
          :email="page.account"
          :expected-code="page.restart.verification.code"
          @attempt="
            emit('action', {
              type: 'verify-restart-code',
              key: page.restart.key,
              code: $event,
              now: Date.now(),
            })
          "
        />
      </template>
      <p v-else-if="step === 'restart-replace'">
        {{ copy.restartReplaceBody }}
      </p>
      <SyncWorkspaceAccess
        v-else-if="item"
        :page="page"
        :remote="item"
        :store="store"
        :local="workspace"
        :restart-form="formId"
        @action="emit('action', $event)"
      />
    </template>
    <div v-if="step === 'sign-in' || step === 'verify'" class="setup-help">
      <SyncSignInHelp />
    </div>

    <template v-if="step !== 'account'" #actions>
      <SituateButton
        v-if="canGoBack"
        variant="secondary"
        size="small"
        @click="emit('action', { type: 'back' })"
        >Back</SituateButton
      >
      <SituateButton v-else variant="secondary" size="small" @click="dismiss"
        >Cancel</SituateButton
      >
      <SituateButton v-if="primary" type="submit" size="small" :form="formId">{{
        primary
      }}</SituateButton>
      <SituateButton
        v-else-if="
          (step === 'recovery-options' || step === 'restart-confirm') && item
        "
        size="small"
        @click="emit('action', { type: 'restart' })"
        >{{
          step === "recovery-options"
            ? copy.restartSyncFromLocal
            : copy.restartSyncContinue
        }}</SituateButton
      >
      <SituateButton
        v-else-if="step === 'restart-replace' && page.restart"
        size="small"
        @click="
          emit('action', {
            type: 'publish-restart',
            key: page.restart.key,
            now: Date.now(),
          })
        "
        >{{ copy.restartReplaceAction }}</SituateButton
      >
      <SituateButton
        v-else-if="step === 'create-account'"
        size="small"
        @click="emit('action', { type: 'create-account' })"
        >Create account</SituateButton
      >
    </template>
  </SituateDialog>
</template>

<style scoped>
h2:focus {
  outline: none;
}
.setup-form {
  display: grid;
  gap: var(--situate-space-2);
}
.setup-form label {
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
}
.setup-form .situate-input {
  inline-size: 100%;
  max-inline-size: none;
}
.setup-accounts {
  margin: 0;
  padding: 0;
  list-style: none;
}
.setup-accounts li {
  border-block-end: 1px solid var(--situate-line);
}
.setup-choice {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-3);
  inline-size: 100%;
  min-block-size: var(--situate-target-min);
  padding: var(--situate-space-4) var(--situate-space-2);
  border: none;
  border-radius: var(--situate-radius-small);
  background: transparent;
  color: var(--situate-ink);
  text-align: start;
  font: inherit;
  font-weight: var(--situate-weight-emphasis);
  overflow-wrap: anywhere;
  cursor: pointer;
}
.setup-choice:hover {
  background: var(--situate-paper);
}
.setup-choice:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-cobalt);
  outline-offset: var(--situate-focus-offset);
}
.setup-next {
  color: var(--situate-muted);
  rotate: -90deg;
}
.setup-add {
  font-size: var(--situate-text-small);
  color: var(--situate-violet-deep);
}
.setup-help {
  margin-block-start: var(--situate-space-3);
}
</style>
