<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useId, useTemplateRef } from "vue";
import { localizeError, t } from "@situate/localization";
import { SituateButton, SituateSelect } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncPairingCode from "./SyncPairingCode.vue";
import { syncPairing, type PairingDeviceChoice } from "./pairing";
import type { CopySelection } from "./restore";

const props = defineProps<{
  email: string;
  selected: CopySelection;
  devices: readonly PairingDeviceChoice[];
}>();
const emit = defineEmits<{ admitted: [] }>();
const id = useId();
const codeHeading = useTemplateRef<HTMLElement>("codeHeading");
const approver = ref("");
const attempt = ref("");
const phase = ref<"choose" | "waitingForCode" | "comparing" | "waitingForPeer">(
  "choose",
);
const code = ref("");
const busy = ref(false);
const error = ref("");
let timer: ReturnType<typeof setTimeout> | undefined;
let alive = true;

function stop(id: string) {
  if (id) void syncPairing({ action: "close", attempt: id }).catch(() => {});
}

function reset() {
  clearTimeout(timer);
  stop(attempt.value);
  attempt.value = "";
  code.value = "";
  phase.value = "choose";
}

onBeforeUnmount(() => {
  alive = false;
  reset();
});

function poll() {
  clearTimeout(timer);
  if (alive && attempt.value)
    timer = setTimeout(() => {
      void advance("poll");
    }, 700);
}

function fail(cause: unknown) {
  reset();
  error.value = typeof cause === "string" ? cause : "syncPairing.failed";
}

async function start() {
  if (
    busy.value ||
    !props.devices.some((device) => device.id === approver.value)
  )
    return;
  busy.value = true;
  try {
    const reply = await syncPairing({
      action: "start",
      email: props.email,
      selected: props.selected,
      approver: approver.value,
    });
    if (reply.kind !== "started") throw new Error();
    if (!alive) {
      stop(reply.attempt);
      return;
    }
    attempt.value = reply.attempt;
    phase.value = "waitingForCode";
    poll();
  } catch (cause) {
    if (alive) fail(cause);
  } finally {
    busy.value = false;
  }
}

async function advance(action: "poll" | "confirmMatch" | "decline") {
  if (!attempt.value || busy.value) return;
  clearTimeout(timer);
  busy.value = true;
  if (action !== "poll") code.value = "";
  try {
    const reply = await syncPairing({ action, attempt: attempt.value });
    if (!alive) return;
    switch (reply.kind) {
      case "waitingForCode":
      case "waitingForPeer":
        phase.value = reply.kind;
        poll();
        break;
      case "comparing":
        phase.value = reply.kind;
        code.value = reply.code;
        await nextTick();
        codeHeading.value?.focus();
        break;
      case "admitted":
        attempt.value = "";
        emit("admitted");
        break;
      case "declined":
        attempt.value = "";
        reset();
        break;
      default:
        throw new Error();
    }
  } catch (cause) {
    if (alive) fail(cause);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="pairing-chooser">
    <form v-if="phase === 'choose'" @submit.prevent="start">
      <label :for="id">{{ t("syncPairing.approvingDevice") }}</label>
      <SituateSelect :id="id" v-model="approver" required :disabled="busy">
        <option value="" disabled>{{ t("syncPairing.chooseDevice") }}</option>
        <option
          v-for="device in devices"
          :key="device.id"
          :value="device.id"
          data-localization-content="user"
        >
          {{ device.label }}
        </option>
      </SituateSelect>
      <SituateButton type="submit" :disabled="busy || !approver">{{
        t("syncPairing.approveOnDevice")
      }}</SituateButton>
    </form>
    <template v-else-if="phase === 'comparing'">
      <h3 ref="codeHeading" tabindex="-1">
        {{ t("syncPairing.compareTitle") }}
      </h3>
      <p>{{ t("syncPairing.compareGuidance") }}</p>
      <SyncPairingCode v-if="code" :code="code" />
      <div class="pairing-actions">
        <SituateButton
          variant="secondary"
          :disabled="busy"
          @click="advance('decline')"
          >{{ t("syncPairing.codesDiffer") }}</SituateButton
        >
        <SituateButton :disabled="busy" @click="advance('confirmMatch')">{{
          t("syncPairing.codesMatch")
        }}</SituateButton>
      </div>
    </template>
    <template v-else>
      <p role="status">
        {{
          t(
            phase === "waitingForCode"
              ? "syncPairing.waitingForDevice"
              : "syncPairing.waitingForApproval",
          )
        }}
      </p>
      <SituateButton
        variant="secondary"
        :disabled="busy"
        @click="advance('decline')"
        >{{ t("syncPairing.cancelRequest") }}</SituateButton
      >
    </template>
  </div>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="error = ''"
  />
</template>

<style scoped>
.pairing-chooser {
  margin-block-end: var(--situate-space-4);
}
.pairing-chooser form {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-2);
}
.pairing-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
  margin-block-start: var(--situate-space-3);
}
</style>
