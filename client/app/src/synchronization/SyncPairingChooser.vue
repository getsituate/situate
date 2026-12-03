<script setup lang="ts">
import { ref, useId, useTemplateRef, watch } from "vue";
import { localizeError, t } from "@situate/localization";
import { SituateButton, SituateSelect } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncPairingCode from "./SyncPairingCode.vue";
import SyncPairingReferences from "./SyncPairingReferences.vue";
import { fullReference, shortReference } from "./pairing-references";
import { usePairingAttempt } from "./usePairingAttempt";
import type { CopySelection } from "./restore";

const props = defineProps<{
  email: string;
  selected: CopySelection;
  devices: readonly string[];
}>();
const emit = defineEmits<{ admitted: [] }>();
const id = useId();
const codeHeading = useTemplateRef<HTMLElement>("codeHeading");
const approver = ref("");
const { phase, code, reference, busy, error, begin, advance } =
  usePairingAttempt("admitted", (result) => {
    if (result === "admitted") emit("admitted");
  });
watch(
  phase,
  (value) => {
    if (value === "comparing") codeHeading.value?.focus();
  },
  { flush: "post" },
);

function start() {
  if (!props.devices.includes(approver.value)) return;
  return begin({
    action: "start",
    email: props.email,
    selected: props.selected,
    approver: approver.value,
  });
}
</script>

<template>
  <div class="pairing-chooser">
    <p>{{ t("syncPairing.matchReferences") }}</p>
    <SyncPairingReferences :device="selected.device" :request="reference" />
    <form v-if="phase === 'idle'" @submit.prevent="start">
      <label :for="id">{{ t("syncPairing.approvingDevice") }}</label>
      <SituateSelect :id="id" v-model="approver" required :disabled="busy">
        <option value="" disabled>{{ t("syncPairing.chooseDevice") }}</option>
        <option
          v-for="device in devices"
          :key="device"
          :value="device"
          data-localization-content="user"
        >
          {{ shortReference(device, devices) }}
        </option>
      </SituateSelect>
      <p v-if="approver">
        {{ t("syncPairing.selectedDeviceReference") }}
        <code dir="ltr" data-localization-content="user">{{
          fullReference(approver)
        }}</code>
      </p>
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
