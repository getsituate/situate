<script setup lang="ts">
import { t, localizeError } from "@situate/localization";
import {
  nextTick,
  onBeforeUnmount,
  ref,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import {
  cancelOpenAiLogin,
  startOpenAiLogin,
  waitOpenAiLogin,
  type Status,
} from "./api";

const props = defineProps<{
  scope: string;
  connectionId?: string;
  label?: string;
  cancelling?: boolean;
}>();
const emit = defineEmits<{ connected: [status: Status]; cancel: [] }>();
const dialogId = useId();
const signInButton =
  useTemplateRef<InstanceType<typeof SituateButton>>("signInButton");
const busy = ref(false);
const error = ref<unknown>("");
let alive = true;
type LoginAttempt = {
  scope: string;
  started: Promise<string>;
  cancelled: boolean;
  cancellation?: Promise<void>;
};
let attempt: LoginAttempt | undefined;
function finish(current: LoginAttempt): void {
  if (attempt !== current) return;
  attempt = undefined;
  if (alive) busy.value = false;
}
async function start(): Promise<void> {
  if (busy.value || props.cancelling) return;
  busy.value = true;
  error.value = "";
  const current: LoginAttempt = {
    scope: props.scope,
    started: startOpenAiLogin(props.scope, props.connectionId, props.label),
    cancelled: false,
  };
  attempt = current;
  const canAcceptResult = () =>
    alive && !current.cancelled && current.scope === props.scope;
  try {
    const id = await current.started;
    if (!canAcceptResult()) return;
    const status = await waitOpenAiLogin(current.scope, id);
    if (!canAcceptResult()) return;
    if (!status.available || status.config?.auth !== "oauth")
      throw status.reason ?? "ai.theSavedConnectionIsUnavailable";
    emit("connected", status);
  } catch (reason) {
    if (canAcceptResult()) {
      error.value =
        typeof reason === "string" && reason.startsWith("native.ai.")
          ? reason
          : "ai.openaiSignInCouldNotFinishCheckYourConnection";
    }
  } finally {
    if (!current.cancelled) finish(current);
  }
}
async function cancelAndWait(): Promise<void> {
  const current = attempt;
  if (!current) return;
  current.cancelled = true;
  current.cancellation ??= (async () => {
    const id = await current.started.catch(() => undefined);
    // Native cancellation waits for cleanup even if the separate wait reply never arrives.
    if (id !== undefined) await cancelOpenAiLogin(current.scope, id);
    finish(current);
  })().catch((reason) => {
    current.cancellation = undefined;
    throw reason;
  });
  await current.cancellation;
}
async function dismissError(): Promise<void> {
  error.value = "";
  await nextTick();
  signInButton.value?.focus();
}
defineExpose({ cancelAndWait });
watch(
  () => props.scope,
  () => {
    void cancelAndWait().catch(() => {});
  },
);
onBeforeUnmount(() => {
  alive = false;
  void cancelAndWait().catch(() => {});
});
</script>

<template>
  <div class="openai-browser-login">
    <div class="sign-in-panel">
      <p>{{ t("ai.yourProviderHandlesSignInNoPasswordIsEntered") }}</p>
      <SituateButton ref="signInButton" @click="start">{{
        t("ai.openSignInInBrowser")
      }}</SituateButton>
    </div>
    <SituateDialog
      :open="busy || !!cancelling"
      :aria-labelledby="`${dialogId}-title`"
      :aria-describedby="`${dialogId}-message`"
      @cancel.prevent="emit('cancel')"
    >
      <template #header>
        <h2 :id="`${dialogId}-title`">{{ t("ai.waitingForChatGPT") }}</h2>
      </template>
      <p :id="`${dialogId}-message`" role="status">
        {{
          t(
            cancelling
              ? "ai.cancellingSignIn"
              : "ai.finishChatGPTSignInInBrowser",
          )
        }}
      </p>
      <template #actions>
        <SituateButton
          variant="secondary"
          autofocus
          :disabled="cancelling"
          @click="emit('cancel')"
          >{{ t("ai.cancelSignIn") }}</SituateButton
        >
      </template>
    </SituateDialog>
    <ErrorDialog
      :open="!!error"
      :message="localizeError(error)"
      @dismiss="dismissError"
    />
  </div>
</template>

<style scoped>
.sign-in-panel p {
  margin: 0;
  line-height: 1.6;
  overflow-wrap: anywhere;
}
.sign-in-panel {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-4);
  padding: var(--situate-space-6);
  background: var(--situate-surface);
  border: 1px solid var(--situate-control-line);
  border-radius: var(--situate-radius-panel-large);
}
</style>
