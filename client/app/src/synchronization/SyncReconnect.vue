<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useId, useTemplateRef } from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncSignIn from "./SyncSignIn.vue";
import SyncIdentity from "./SyncIdentity.vue";
import { syncName } from "./sync-names";
import { workspaceReconnect, type ReconnectCandidate } from "./reconnect";

const props = defineProps<{ scope: string; workspaceName: string }>();
const id = useId();
const trigger = useTemplateRef<InstanceType<typeof SituateButton>>("trigger");
const signIn = ref(false);
const candidate = ref<ReconnectCandidate>();
const busy = ref(false);
const error = ref<"syncReconnect.unverified" | "syncExchange.actionFailed">();
let active = true;

function cancel(confirmationId: string) {
  void workspaceReconnect(props.scope, {
    action: "cancel",
    confirmationId,
  }).catch(() => {});
}

onBeforeUnmount(() => {
  active = false;
  if (candidate.value && !busy.value) cancel(candidate.value.confirmationId);
});

async function focusTrigger() {
  await nextTick();
  trigger.value?.element?.focus();
}

async function dismissReview() {
  if (busy.value || !candidate.value) return;
  cancel(candidate.value.confirmationId);
  candidate.value = undefined;
  await focusTrigger();
}

function showError(cause: unknown) {
  if (!active) return;
  error.value =
    cause === "syncReconnect.unverified" ? cause : "syncExchange.actionFailed";
}

async function prepare(email: string) {
  signIn.value = false;
  busy.value = true;
  try {
    const reply = await workspaceReconnect(props.scope, {
      action: "prepare",
      email,
    });
    if (reply.kind !== "prepared") throw new Error();
    if (active) candidate.value = reply;
    else cancel(reply.confirmationId);
  } catch (cause) {
    showError(cause);
  } finally {
    if (active) busy.value = false;
  }
}

async function confirm() {
  if (busy.value || !candidate.value) return;
  busy.value = true;
  try {
    const reply = await workspaceReconnect(props.scope, {
      action: "confirm",
      confirmationId: candidate.value.confirmationId,
    });
    if (reply.kind !== "resumed") throw new Error();
  } catch (cause) {
    showError(cause);
  } finally {
    if (active) {
      candidate.value = undefined;
      busy.value = false;
    }
  }
}
</script>

<template>
  <SituateButton
    ref="trigger"
    size="small"
    :disabled="busy"
    @click="signIn = true"
  >
    {{ t("syncReconnect.action") }}
  </SituateButton>
  <SyncSignIn
    v-if="signIn"
    setup
    :scope="scope"
    @close="
      signIn = false;
      focusTrigger();
    "
    @continue="prepare"
  />
  <SituateDialog
    v-if="candidate"
    open
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="dismissReview"
  >
    <template #header>
      <h2 :id="`${id}-title`">{{ t("syncReconnect.action") }}</h2>
    </template>
    <p>{{ t("syncReconnect.confirmHelp", { workspace: workspaceName }) }}</p>
    <dl class="reconnect-folder">
      <dt>{{ t("syncReconnect.folder") }}</dt>
      <dd data-localization-content="user">{{ candidate.folder }}</dd>
    </dl>
    <SyncIdentity
      kind="workspace"
      :name="syncName(candidate.copy)"
      :detail="t('syncIdentity.workspaceName')"
    />
    <template #actions>
      <SituateButton
        variant="secondary"
        autofocus
        :disabled="busy"
        @click="dismissReview"
      >
        {{ t("navigation.cancel") }}
      </SituateButton>
      <SituateButton :disabled="busy" @click="confirm">
        {{ t("syncExchange.resume") }}
      </SituateButton>
    </template>
  </SituateDialog>
  <ErrorDialog
    v-if="error"
    open
    :message="
      error === 'syncReconnect.unverified'
        ? t('syncReconnect.unverified', { download: t('syncRestore.bring') })
        : t('syncExchange.actionFailed')
    "
    @dismiss="
      error = undefined;
      focusTrigger();
    "
  />
</template>

<style scoped>
.reconnect-folder {
  font-size: var(--situate-text-small);
}
dd {
  margin: 0;
  overflow-wrap: anywhere;
}
</style>
