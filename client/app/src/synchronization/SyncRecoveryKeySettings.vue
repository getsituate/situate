<script setup lang="ts">
import {
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  useId,
  useTemplateRef,
} from "vue";
import { localizeError, t, type MessageKey } from "@situate/localization";
import { SituateButton, SituateCheckbox, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncRecoveryKeyValue from "./SyncRecoveryKeyValue.vue";
import SyncSignIn from "./SyncSignIn.vue";
import { readSyncSetting } from "./settings-read";
import {
  workspaceSyncReplacement,
  type ReplacementReply,
  type ReplacementStatus,
} from "./replacement";

const props = defineProps<{ scope: string; allowRestart: boolean }>();
const scope = props.scope;
const id = useId();
const action = useTemplateRef<InstanceType<typeof SituateButton>>("action");
const heading = useTemplateRef<HTMLElement>("heading");
const status = ref<ReplacementStatus>();
const step = ref<"signIn" | "save">();
const busy = ref(false);
const key = ref("");
const saved = ref(false);
const changed = ref(false);
const error = ref<MessageKey>();
let next: "prepare" | "check" | "retryOriginal" = "prepare";
let attemptId: string | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
let active = true;
const call = (request: Parameters<typeof workspaceSyncReplacement>[1]) =>
  workspaceSyncReplacement(scope, request);

async function refresh() {
  const reply = await readSyncSetting(
    () => active,
    () => call({ action: "status" }),
  );
  if (active && (reply?.kind === "ready" || reply?.kind === "pending"))
    status.value = reply;
}

onMounted(() => void refresh().catch(() => {}));
onBeforeUnmount(() => {
  active = false;
  discardPreview();
});

function hideKey() {
  clearTimeout(timer);
  timer = undefined;
  key.value = "";
  saved.value = false;
}

function discardPreview() {
  hideKey();
  const id = attemptId;
  attemptId = undefined;
  if (id) void call({ action: "cancel", attemptId: id }).catch(() => {});
}

defineExpose({ focusHeading: () => heading.value?.focus() });

async function focusAction() {
  await nextTick();
  if (active && !error.value) (action.value?.element ?? heading.value)?.focus();
}

function begin(action: typeof next) {
  if (busy.value || step.value) return;
  next = action;
  step.value = "signIn";
  changed.value = false;
}

function close() {
  discardPreview();
  step.value = undefined;
  void focusAction();
}

async function handleOutcome(reply: ReplacementReply) {
  if (reply.kind === "committed") {
    status.value = { kind: "ready" };
    changed.value = true;
  } else if (reply.kind === "rejectedStale") {
    status.value = { kind: "ready" };
    error.value = "syncReplacement.stale";
  } else if (reply.kind === "unconfirmed") {
    await refresh().catch(() => {});
    if (active) error.value = "syncReplacement.keepBoth";
  } else throw new Error();
}

function failed(cause: unknown, fallback: MessageKey) {
  if (cause === "busy") return "syncReplacement.busy";
  if (cause === "sessionExpired") return "syncReplacement.signInAgain";
  return fallback;
}

async function continueWith(email: string) {
  if (busy.value || step.value !== "signIn") return;
  const intent = next;
  step.value = undefined;
  busy.value = true;
  try {
    if (intent === "prepare") {
      const id = crypto.randomUUID();
      attemptId = id;
      const reply = await call({ action: "prepare", email, attemptId: id });
      if (!active) {
        if (reply.kind === "key")
          void call({ action: "cancel", attemptId: id }).catch(() => {});
        return;
      }
      if (reply.kind === "pending") {
        status.value = reply;
        discardPreview();
      } else if (reply.kind === "key") {
        key.value = reply.key;
        step.value = "save";
        timer = setTimeout(() => {
          if (step.value !== "save") return;
          close();
          error.value = "syncReplacement.expired";
        }, reply.expiresInSeconds * 1000);
      } else throw new Error();
    } else {
      if (status.value?.kind !== "pending") throw new Error();
      const reply = await call({
        action: intent,
        email,
        operationId: status.value.operationId,
      });
      if (active) await handleOutcome(reply);
    }
  } catch (cause) {
    if (active) {
      discardPreview();
      await refresh().catch(() => {});
      if (active)
        error.value = failed(
          cause,
          intent === "prepare"
            ? "syncReplacement.prepareFailed"
            : "syncReplacement.keepBoth",
        );
    }
  } finally {
    busy.value = false;
    if (!step.value) void focusAction();
  }
}

async function confirmSaved() {
  if (busy.value || step.value !== "save" || !saved.value || !attemptId) return;
  const id = attemptId;
  step.value = undefined;
  hideKey();
  busy.value = true;
  try {
    const reply = await call({ action: "confirmSaved", attemptId: id });
    if (active) await handleOutcome(reply);
  } catch (cause) {
    if (active) {
      await refresh().catch(() => {});
      if (active) error.value = failed(cause, "syncReplacement.keepBoth");
    }
  } finally {
    discardPreview();
    busy.value = false;
    void focusAction();
  }
}

function dismissError() {
  error.value = undefined;
  void focusAction();
}
</script>

<template>
  <section
    v-if="status || allowRestart"
    class="settings-group sync-utility"
    :aria-labelledby="`${id}-heading`"
  >
    <header class="sync-utility-heading">
      <h3 :id="`${id}-heading`" ref="heading" tabindex="-1">
        {{ t("syncReplacement.title") }}
      </h3>
      <slot name="help" />
    </header>
    <template v-if="status?.kind === 'pending'">
      <p class="sync-utility-state" role="status">
        {{ t("syncReplacement.keepBoth") }}
      </p>
      <div class="replacement-actions">
        <SituateButton
          ref="action"
          type="button"
          size="small"
          :disabled="busy"
          @click="begin('check')"
        >
          {{ t("syncReplacement.check") }}
        </SituateButton>
        <SituateButton
          variant="secondary"
          type="button"
          size="small"
          :disabled="busy"
          @click="begin('retryOriginal')"
        >
          {{ t("syncReplacement.retry") }}
        </SituateButton>
      </div>
    </template>
    <template v-else-if="status">
      <p v-if="changed" class="sync-utility-state" role="status">
        {{ t("syncReplacement.changed") }}
      </p>
      <SituateButton
        ref="action"
        variant="secondary"
        type="button"
        size="small"
        :disabled="busy"
        @click="begin('prepare')"
      >
        {{ t("syncReplacement.replace") }}
      </SituateButton>
    </template>
    <p v-if="busy" class="sync-utility-state" role="status">
      {{ t("syncReplacement.working") }}
    </p>
  </section>
  <SyncSignIn
    v-if="step === 'signIn'"
    setup
    :scope="scope"
    @close="close"
    @continue="continueWith"
  />
  <SituateDialog
    v-if="step === 'save'"
    open
    :aria-labelledby="`${id}-title`"
    :aria-describedby="`${id}-description`"
    @cancel.prevent="close"
  >
    <template #header>
      <h2 :id="`${id}-title`" tabindex="-1" autofocus>
        {{ t("syncReplacement.saveTitle") }}
      </h2>
    </template>
    <form :id="id" class="replacement-key" @submit.prevent="confirmSaved">
      <p :id="`${id}-description`">{{ t("syncReplacement.saveHelp") }}</p>
      <SyncRecoveryKeyValue :value="key" />
      <label :for="`${id}-saved`">
        <SituateCheckbox :id="`${id}-saved`" v-model="saved" required />
        {{ t("syncSetup.saved") }}
      </label>
    </form>
    <template #actions>
      <SituateButton variant="secondary" type="button" @click="close">{{
        t("navigation.cancel")
      }}</SituateButton>
      <SituateButton :form="id" type="submit" :disabled="!saved">{{
        t("syncReplacement.replace")
      }}</SituateButton>
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="dismissError"
  />
</template>

<style scoped>
.replacement-key {
  display: grid;
  gap: var(--situate-space-3);
}
.replacement-key p {
  margin: 0;
}
.replacement-key label,
.replacement-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2);
}
.replacement-key label {
  min-block-size: var(--situate-target-min);
}
</style>
