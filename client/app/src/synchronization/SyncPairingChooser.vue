<script setup lang="ts">
import { ref, useId, useTemplateRef, watch } from "vue";
import { localizeError, t } from "@situate/localization";
import { SituateButton, SituateLoading, SituateSelect } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncPairingCode from "./SyncPairingCode.vue";
import { deviceLabel, type DisplayNames } from "./display-names";
import { usePairingAttempt } from "./usePairingAttempt";
import type { CopySelection } from "./restore";

const props = defineProps<{
  email: string;
  selected: CopySelection;
  devices: readonly string[];
  names?: DisplayNames;
}>();
const emit = defineEmits<{ admitted: [] }>();
const id = useId();
const codeHeading = useTemplateRef<HTMLElement>("codeHeading");
const approver = ref("");
const { phase, code, busy, error, begin, advance } = usePairingAttempt(
  "admitted",
  (result) => {
    if (result === "admitted") emit("admitted");
  },
);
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
    <div v-if="phase === 'idle'" class="pairing-device">
      <label :for="id">{{ t("syncPairing.approvingDevice") }}</label>
      <SituateSelect :id="id" v-model="approver" :disabled="busy">
        <option value="" disabled>{{ t("syncPairing.chooseDevice") }}</option>
        <option
          v-for="device in devices"
          :key="device"
          :value="device"
          data-localization-content="user"
        >
          {{ deviceLabel(device, names) }}
        </option>
      </SituateSelect>
      <SituateButton :busy="busy" :disabled="!approver" @click="start">{{
        t(busy ? "syncPairing.sendingRequest" : "syncPairing.sendRequest")
      }}</SituateButton>
    </div>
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
      <p v-if="phase === 'waitingForCode'">
        {{
          t("syncPairing.requestSent", { device: deviceLabel(approver, names) })
        }}
      </p>
      <SituateLoading
        pending
        immediate
        placement="inline"
        :label="
          phase === 'waitingForCode'
            ? t('syncPairing.waitingForApproval')
            : t('syncPairing.waitingForConfirmation', {
                device: deviceLabel(approver, names),
              })
        "
      />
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
  display: grid;
  justify-items: start;
  gap: var(--situate-space-3);
  margin-block-end: var(--situate-space-4);
}
.pairing-chooser :is(h3, p) {
  margin: 0;
}
.pairing-device {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-2);
}
.pairing-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
}
</style>
