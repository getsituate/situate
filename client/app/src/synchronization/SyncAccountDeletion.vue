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
import { t } from "@situate/localization";
import {
  SituateButton,
  SituateDialog,
  SituateField,
  SituateInput,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import { syncAccountDeletion as requestDeletion } from "./account-deletion";
import type { RestoreAccount } from "./restore";
import SyncIdentity from "./SyncIdentity.vue";
import { useCodeWait } from "./useCodeWait";
import { workspaceLabel, type DisplayNames } from "./display-names";

const props = defineProps<{
  email: string;
  scope?: string;
  canDownload: boolean;
}>();
const scope = props.scope;
const syncAccountDeletion = (request: Parameters<typeof requestDeletion>[0]) =>
  requestDeletion(request, scope);
const emit = defineEmits<{
  close: [];
  deleted: [];
  download: [account: RestoreAccount];
}>();
const id = useId();
const heading = useTemplateRef<HTMLElement>("heading");
const field = useTemplateRef<InstanceType<typeof SituateInput>>("field");
const step = ref<"review" | "code" | "confirm">("review");
const busy = ref(true);
const code = ref("");
const rejected = ref(false);
const error = ref("");
const codeWait = useCodeWait();
const terminal = ref<"close" | "deleted">();
const review = ref<
  DisplayNames & {
    flow: string;
    account: string;
    device: string;
    copies: string[];
  }
>();
const copies = computed(() => review.value?.copies ?? []);
let active = true;

function cancelFlow() {
  const flow = review.value?.flow;
  review.value = undefined;
  if (flow)
    void syncAccountDeletion({ action: "cancel", flow }).catch(() => {});
}

onBeforeUnmount(() => {
  active = false;
  cancelFlow();
});

onMounted(async () => {
  try {
    const reply = await syncAccountDeletion({
      action: "review",
      email: props.email,
    });
    if (reply.kind !== "review") throw new Error();
    if (!active) {
      void syncAccountDeletion({ action: "cancel", flow: reply.flow }).catch(
        () => {},
      );
      return;
    }
    review.value = reply;
  } catch {
    if (active) {
      terminal.value = "close";
      error.value = t("syncDeletion.reviewFailed");
    }
  } finally {
    if (active) busy.value = false;
  }
});

function leave(download = false) {
  if (busy.value) return;
  const selected = review.value;
  cancelFlow();
  if (download && selected) {
    emit("download", {
      email: props.email,
      account: selected.account,
      device: selected.device,
    });
  } else emit("close");
}

function dismissError() {
  codeWait.clear();
  error.value = "";
  if (terminal.value === "deleted") emit("deleted");
  else if (terminal.value === "close") emit("close");
}

async function sendCode() {
  if (busy.value || step.value !== "review" || !review.value) return;
  busy.value = true;
  try {
    const reply = await syncAccountDeletion({
      action: "sendCode",
      flow: review.value.flow,
    });
    if (!active) return;
    if (reply.kind !== "codeSent") throw new Error();
    step.value = "code";
    await nextTick();
    field.value?.focus();
  } catch (cause) {
    if (!active) return;
    if ((cause as { reason?: unknown } | null)?.reason === "throttled") {
      codeWait.start(cause);
      error.value = t("syncPilot.waitForCode");
    } else error.value = t("syncDeletion.couldNotSendCode");
  } finally {
    if (active) busy.value = false;
  }
}

async function verify() {
  if (busy.value || step.value !== "code" || !review.value) return;
  busy.value = true;
  rejected.value = false;
  try {
    const reply = await syncAccountDeletion({
      action: "verifyCode",
      flow: review.value.flow,
      code: code.value,
    });
    if (!active) return;
    if (reply.kind !== "verified") throw new Error();
    code.value = "";
    step.value = "confirm";
    await nextTick();
    heading.value?.focus();
  } catch (cause) {
    if (!active) return;
    if ((cause as { reason?: unknown } | null)?.reason === "rejected") {
      rejected.value = true;
      await nextTick();
      field.value?.focus();
    } else {
      terminal.value = "close";
      error.value = t("syncDeletion.verificationFailed");
    }
  } finally {
    if (active) busy.value = false;
  }
}

async function confirm() {
  if (busy.value || step.value !== "confirm" || !review.value) return;
  busy.value = true;
  const { flow } = review.value;
  review.value = undefined;
  try {
    const reply = await syncAccountDeletion({ action: "confirm", flow });
    if (!active) return;
    if (reply.kind !== "deleted") throw new Error();
    if (reply.credentialCleanupPending) {
      terminal.value = "deleted";
      error.value = t("syncDeletion.cleanupPending");
    } else emit("deleted");
  } catch {
    if (active) {
      terminal.value = "close";
      error.value = t("syncDeletion.unconfirmed", { email: props.email });
    }
  } finally {
    if (active) busy.value = false;
  }
}
</script>

<template>
  <SituateDialog
    :open="!terminal"
    :aria-labelledby="`${id}-title`"
    :aria-describedby="`${id}-account`"
    @cancel.prevent="leave()"
  >
    <template #header>
      <h2 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{
          step === "code"
            ? t("syncDeletion.verifyTitle")
            : t("syncDeletion.title")
        }}
      </h2>
    </template>
    <p :id="`${id}-account`">
      <strong
        ><bdi data-localization-content="user">{{ email }}</bdi></strong
      >
    </p>
    <form v-if="step === 'code'" :id="`${id}-code`" @submit.prevent="verify">
      <SituateField
        :label="t('syncPilot.code')"
        :help="t('syncPilot.codeHelp', { email })"
        :error="rejected ? t('syncDeletion.codeRejected') : undefined"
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
          @update:model-value="rejected = false"
        />
      </SituateField>
    </form>
    <template v-else>
      <p>{{ t("syncDeletion.effect") }}</p>
      <template v-if="review">
        <p v-if="copies.length" :id="`${id}-copies`">
          <strong>{{ t("syncDeletion.copies") }}</strong>
        </p>
        <ul
          v-if="copies.length"
          :aria-labelledby="`${id}-copies`"
          class="affected-workspaces"
        >
          <li v-for="copy in copies" :key="copy">
            <SyncIdentity
              kind="workspace"
              :name="workspaceLabel(copy, review)"
            />
          </li>
        </ul>
        <p v-else>{{ t("syncRestore.noCopies") }}</p>
      </template>
    </template>
    <p v-if="busy" role="status">{{ t("workspace.working") }}</p>
    <template #actions>
      <SituateButton
        variant="secondary"
        autofocus
        :disabled="busy"
        @click="leave()"
        >{{ t("navigation.cancel") }}</SituateButton
      >
      <template v-if="step === 'review'">
        <SituateButton
          v-if="canDownload && copies.length"
          variant="secondary"
          :disabled="busy"
          @click="leave(true)"
          >{{ t("syncDeletion.downloadFirst") }}</SituateButton
        >
        <SituateButton :disabled="busy || !review" @click="sendCode">{{
          t("syncDeletion.continueVerification")
        }}</SituateButton>
      </template>
      <SituateButton
        v-else-if="step === 'code'"
        type="submit"
        :form="`${id}-code`"
        :disabled="busy"
        >{{ t("syncPilot.verify") }}</SituateButton
      >
      <SituateButton
        v-else
        variant="danger"
        :disabled="busy || !review"
        @click="confirm"
        >{{ t("syncDeletion.action") }}</SituateButton
      >
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :timer="codeWait.ticking.value"
    :message="codeWait.message.value ?? error"
    @dismiss="dismissError"
  />
</template>

<style scoped>
bdi {
  overflow-wrap: anywhere;
}
.affected-workspaces {
  max-block-size: 12rem;
  overflow: auto;
}
</style>
