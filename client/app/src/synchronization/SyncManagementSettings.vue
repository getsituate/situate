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
import { SituateButton } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncIdentity from "./SyncIdentity.vue";
import SyncManagementConfirmation from "./SyncManagementConfirmation.vue";
import SyncSignIn from "./SyncSignIn.vue";
import { manageChooserCopy, type ChooserSelection } from "./chooserManagement";
import {
  workspaceSyncManagement,
  type DevicesReply,
  type ManagementDraft,
  type ManagementReply,
  type ManagementRequest,
  type ManagementResult,
} from "./management";
import type { RestoreCopy } from "./restore";
import { deviceLabel } from "./display-names";

const props = defineProps<
  | { scope: string; workspaceName: string; chooser?: never }
  | {
      scope?: never;
      workspaceName: string;
      chooser: ChooserSelection & { email: string };
    }
>();
const emit = defineEmits<{ deleted: []; download: [copy: RestoreCopy] }>();
const id = useId();
const heading = useTemplateRef<HTMLElement>("heading");
const entry = useTemplateRef<InstanceType<typeof SituateButton>>("entry");
const email = ref("");
const signingIn = ref(false);
const busy = ref(false);
const error = ref<MessageKey>();
const codeRejected = ref(false);
const devices = ref<DevicesReply>();
const draft = ref<ManagementDraft>();
const outcome = ref<Exclude<ManagementResult, { kind: "idle" }>>();
const needsOutcome = ref(false);
const deleted = ref(false);
const announcement = ref("");
const canChange = computed(
  () =>
    !!devices.value && !deleted.value && !outcome.value && !needsOutcome.value,
);
let active = true;
let returnTo: HTMLElement | null = null;

function deviceName(device: string) {
  return deviceLabel(device, devices.value);
}

function requestManagement(request: ManagementRequest) {
  if (props.chooser) {
    const { owner, copyId } = props.chooser;
    return manageChooserCopy({ owner, copyId }, request);
  }
  return workspaceSyncManagement(props.scope, request);
}

function cancelToken(id: string) {
  return requestManagement({ action: "cancel", id });
}

onMounted(() => {
  if (props.chooser) void selectAccount(props.chooser.email);
});

onBeforeUnmount(() => {
  active = false;
  if (draft.value && "id" in draft.value)
    void cancelToken(draft.value.id).catch(() => {});
});

async function focusEntry() {
  await nextTick();
  if (!active || error.value) return;
  if (returnTo?.isConnected && !returnTo.matches(":disabled")) returnTo.focus();
  else (entry.value?.element ?? heading.value)?.focus();
}

function problem(cause: unknown, fallback: MessageKey): MessageKey {
  switch (cause) {
    case "sessionExpired":
      return "syncManagement.signInAgain";
    case "invalidIntent":
      return "syncManagement.selectionChanged";
    case "capacity":
      return "syncManagement.capacity";
    case "busy":
      return "syncManagement.busy";
    default:
      return fallback;
  }
}

async function run(task: () => Promise<void>, fallback: MessageKey) {
  if (busy.value) return;
  busy.value = true;
  try {
    await task();
  } catch (cause) {
    if (active) error.value = problem(cause, fallback);
  } finally {
    if (active) busy.value = false;
  }
}

async function readDevices() {
  const reply = await requestManagement({
    action: "list",
    email: email.value,
  });
  if (!active) return;
  if (
    reply.kind !== "devices" ||
    (props.chooser &&
      (reply.copyId !== props.chooser.copyId ||
        reply.currentDeviceId !== props.chooser.owner.device))
  )
    throw new Error();
  devices.value = reply;
}

function showOutcome(reply: ManagementReply) {
  if (reply.kind === "idle") {
    needsOutcome.value = false;
    outcome.value = undefined;
    return;
  }
  if (reply.kind !== "pending" && reply.kind !== "resolved") throw new Error();
  outcome.value = reply;
  needsOutcome.value = false;
  if (reply.kind !== "resolved") return;
  if (reply.outcome.kind === "rejected") {
    error.value =
      reply.outcome.reason === "unusableProof"
        ? "syncManagement.codeExpired"
        : problem(reply.outcome.reason, "syncManagement.changeRejected");
  } else if (reply.operation.intent.kind === "delete") {
    devices.value = undefined;
    deleted.value = true;
    emit("deleted");
  } else {
    const removed = reply.operation.intent.deviceId;
    announcement.value = t("syncManagement.revoked", {
      name: deviceName(removed),
    });
    if (devices.value) {
      devices.value = {
        ...devices.value,
        devices: devices.value.devices.filter((id) => id !== removed),
      };
    }
  }
}

async function checkOutcome() {
  await run(async () => {
    needsOutcome.value = true;
    const reply = await requestManagement({
      action: "lookup",
      email: email.value,
    });
    if (!active) return;
    showOutcome(reply);
    if (!deleted.value && !outcome.value && !devices.value) await readDevices();
  }, "syncManagement.checkFailed");
}

async function selectAccount(address: string) {
  signingIn.value = false;
  if (email.value !== address) {
    devices.value = undefined;
    outcome.value = undefined;
    needsOutcome.value = false;
    // The local binding is unchanged when a different saved sign-in is chosen.
    announcement.value = "";
  }
  email.value = address;
  await checkOutcome();
  await focusEntry();
}

async function refresh() {
  devices.value = undefined;
  await run(readDevices, "syncManagement.devicesFailed");
}

function useDraft(next: ManagementDraft) {
  if (active) draft.value = next;
  else if ("id" in next) void cancelToken(next.id).catch(() => {});
}

async function prepareFence(deviceId: string, event: MouseEvent) {
  if (!canChange.value || deviceId === devices.value?.currentDeviceId) return;
  returnTo = event.currentTarget as HTMLElement;
  announcement.value = "";
  await run(async () => {
    const reply = await requestManagement({
      action: "prepareFence",
      email: email.value,
      deviceId,
    });
    if (reply.kind !== "fencePrepared") throw new Error();
    if (reply.deviceId !== deviceId) {
      await cancelToken(reply.confirmationId);
      throw new Error();
    }
    useDraft({ kind: "fence", id: reply.confirmationId, deviceId });
  }, "syncManagement.prepareFailed");
}

function prepareDeletion(event: MouseEvent) {
  if (!canChange.value || busy.value) return;
  returnTo = event.currentTarget as HTMLElement;
  announcement.value = "";
  codeRejected.value = false;
  draft.value = { kind: "startDeletion" };
}

function downloadFirst() {
  const { chooser } = props;
  const listed = devices.value;
  if (
    busy.value ||
    !chooser ||
    !listed ||
    draft.value?.kind !== "startDeletion"
  )
    return;
  draft.value = undefined;
  emit("download", {
    ...chooser.owner,
    email: chooser.email,
    copy: chooser.copyId,
    name: listed.workspaceNames?.[chooser.copyId] ?? props.workspaceName,
    deviceNames: listed.deviceNames,
    devices: listed.devices.filter((device) => device !== chooser.owner.device),
  });
}

async function cancelDraft() {
  const current = draft.value;
  if (busy.value || !current) return;
  if ("id" in current) {
    await run(async () => {
      const reply = await cancelToken(current.id);
      if (reply.kind !== "cancelled") throw new Error();
      if (active) draft.value = undefined;
    }, "syncManagement.cancelFailed");
  } else draft.value = undefined;
  await focusEntry();
}

async function submit(code?: string) {
  const current = draft.value;
  if (busy.value || !current) return;
  const bindingEmail = email.value;
  switch (current.kind) {
    case "startDeletion":
      await run(async () => {
        const reply = await requestManagement({
          action: "startDeletion",
          email: bindingEmail,
        });
        if (reply.kind !== "deletionCode") throw new Error();
        useDraft({ kind: "code", id: reply.challengeId });
      }, "syncManagement.codeSendFailed");
      break;
    case "code":
      if (!code || !/^\d{6}$/.test(code)) return;
      codeRejected.value = false;
      await run(async () => {
        try {
          const reply = await requestManagement({
            action: "verifyDeletionCode",
            email: bindingEmail,
            challengeId: current.id,
            code,
          });
          if (reply.kind !== "deletionVerified") throw new Error();
          useDraft({ kind: "delete", id: reply.confirmationId });
        } catch (cause) {
          if (cause !== "rejected") throw cause;
          if (active) codeRejected.value = true;
        }
      }, "syncManagement.codeCheckFailed");
      break;
    case "fence":
    case "delete":
      await run(async () => {
        needsOutcome.value = true;
        draft.value = undefined;
        const reply = await requestManagement({
          action: current.kind === "fence" ? "confirmFence" : "confirmDeletion",
          email: bindingEmail,
          confirmationId: current.id,
        });
        if (reply.kind !== "resolved") throw new Error();
        if (active) showOutcome(reply);
      }, "syncManagement.changeUnconfirmed");
      await focusEntry();
  }
}

async function retry() {
  const current = outcome.value;
  if (
    current?.kind !== "pending" ||
    (props.chooser && current.operation.intent.kind === "delete")
  )
    return;
  await run(async () => {
    needsOutcome.value = true;
    outcome.value = undefined;
    const reply = await requestManagement({
      action: "retryOriginal",
      email: email.value,
      operationId: current.operation.id,
    });
    if (reply.kind !== "resolved") throw new Error();
    if (active) showOutcome(reply);
  }, "syncManagement.changeUnconfirmed");
}

async function acknowledge() {
  const current = outcome.value;
  if (current?.kind !== "resolved") return;
  await run(async () => {
    const reply = await requestManagement({
      action: "acknowledge",
      email: email.value,
      operationId: current.operation.id,
    });
    if (reply.kind !== "acknowledged") throw new Error();
    if (!active) return;
    outcome.value = undefined;
    if (!deleted.value && !devices.value) await readDevices();
  }, "syncManagement.checkFailed");
  await focusEntry();
}

function dismissError() {
  error.value = undefined;
  if (!draft.value) void focusEntry();
}
</script>

<template>
  <section
    class="settings-group sync-management"
    :class="{ 'sync-utility': !chooser }"
    :aria-labelledby="`${id}-title`"
  >
    <header class="sync-utility-heading">
      <component
        :is="chooser ? 'h3' : 'h4'"
        :id="`${id}-title`"
        ref="heading"
        tabindex="-1"
      >
        {{ t("syncManagement.title") }}
      </component>
      <slot name="help" />
    </header>
    <SyncIdentity v-if="chooser" kind="workspace" :name="workspaceName" />
    <p v-if="deleted" role="status">{{ t("syncManagement.deleted") }}</p>
    <SituateButton
      v-if="!email"
      ref="entry"
      variant="secondary"
      size="small"
      @click="signingIn = true"
      >{{ t("syncManagement.open") }}</SituateButton
    >
    <div v-else class="sync-utility-state">
      <p class="sync-management-reference">
        {{ t("syncManagement.account", { email }) }}
      </p>
      <p v-if="busy" role="status">{{ t("workspace.working") }}</p>
      <section v-if="devices && !deleted" :aria-labelledby="`${id}-devices`">
        <component :is="chooser ? 'h4' : 'h5'" :id="`${id}-devices`">{{
          t("syncManagement.devices")
        }}</component>
        <ul v-if="devices.devices.length" class="sync-management-devices">
          <li v-for="device in devices.devices" :key="device">
            <SyncIdentity
              kind="device"
              :name="deviceName(device)"
              :detail="
                device === devices.currentDeviceId
                  ? t('syncIdentity.thisMac')
                  : undefined
              "
            />
            <SituateButton
              v-if="device !== devices.currentDeviceId && canChange"
              variant="ghost"
              size="small"
              :aria-label="
                t('syncManagement.revokeDevice', { name: deviceName(device) })
              "
              :disabled="busy"
              @click="prepareFence(device, $event)"
              >{{ t("syncManagement.revoke") }}</SituateButton
            >
          </li>
        </ul>
        <p v-else>{{ t("syncManagement.noDevices") }}</p>
      </section>
      <p
        v-if="outcome?.kind === 'pending'"
        role="status"
        class="sync-management-reference"
      >
        {{
          outcome.operation.intent.kind === "delete"
            ? t("syncManagement.pendingDeletion")
            : t("syncManagement.pendingFence", {
                name: deviceName(outcome.operation.intent.deviceId),
              })
        }}
      </p>
      <div class="sync-management-actions">
        <SituateButton
          v-if="canChange"
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="prepareDeletion"
          >{{ t("syncManagement.delete") }}</SituateButton
        >
        <SituateButton
          v-if="!deleted && !needsOutcome && !outcome"
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="refresh"
          >{{ t("syncManagement.refreshDevices") }}</SituateButton
        >
        <SituateButton
          v-if="needsOutcome || outcome?.kind === 'pending'"
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="checkOutcome"
          >{{ t("syncManagement.checkOutcome") }}</SituateButton
        >
        <SituateButton
          v-if="
            outcome?.kind === 'pending' &&
            (!chooser || outcome.operation.intent.kind !== 'delete')
          "
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="retry"
          >{{ t("syncManagement.retryOriginal") }}</SituateButton
        >
        <SituateButton
          v-if="outcome?.kind === 'resolved'"
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="acknowledge"
          >{{ t("syncManagement.acknowledge") }}</SituateButton
        >
        <SituateButton
          v-if="!deleted && !chooser"
          variant="ghost"
          size="small"
          :disabled="busy"
          @click="signingIn = true"
          >{{ t("syncManagement.chooseSignIn") }}</SituateButton
        >
      </div>
      <span class="sr-only" role="status">{{ announcement }}</span>
    </div>
  </section>
  <SyncSignIn
    v-if="signingIn"
    setup
    :scope="props.scope"
    :choose="!!email"
    @close="
      signingIn = false;
      focusEntry();
    "
    @continue="selectAccount"
  />
  <SyncManagementConfirmation
    v-if="draft && !error"
    :draft="draft"
    :workspace-name="workspaceName"
    :device-name="
      draft.kind === 'fence' ? deviceName(draft.deviceId) : undefined
    "
    :email="email"
    :busy="busy"
    :code-rejected="codeRejected"
    :can-download="!!chooser"
    @download="downloadFirst"
    @edit-code="codeRejected = false"
    @cancel="cancelDraft"
    @submit="submit"
  />
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="dismissError"
  />
</template>

<style scoped>
.sync-management-devices {
  list-style: none;
  margin: 0;
  padding: 0;
}
.sync-management-devices li,
.sync-management-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2) var(--situate-space-3);
}
.sync-management-devices li {
  justify-content: space-between;
  padding-block: var(--situate-space-2);
}
.sync-management-devices li + li {
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
.sync-management-reference {
  min-inline-size: 0;
  overflow-wrap: anywhere;
}
</style>
