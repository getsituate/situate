<script setup lang="ts">
import { invoke, isTauri } from "@tauri-apps/api/core";
import { nextTick, ref, useId } from "vue";
import copy from "../localization/en.synchronization.json";
import { SituateButton, SituateCheckbox, SituateDialog } from "../ui";
import { recoveryKey } from "./model";
import { downloadRecoveryKeyPdf } from "./recovery-key-pdf";

const props = defineProps<{
  form: string;
  version: number;
  workspace: string;
  replacing: boolean;
}>();
const emit = defineEmits<{ saved: [] }>();
const field = useId();
const errorTitle = useId();
const errorBody = useId();
const saved = ref(false);
const pdfError = ref(false);
const native = isTauri();
const opening = ref(false);
const pdfButton = ref<InstanceType<typeof SituateButton>>();
async function dismissPdfError() {
  pdfError.value = false;
  await nextTick();
  pdfButton.value?.focus({ preventScroll: true });
}
async function openPdf(event: MouseEvent) {
  (event.currentTarget as HTMLElement).focus();
  if (!native) {
    downloadRecoveryKeyPdf(props.workspace, props.version);
    return;
  }
  opening.value = true;
  try {
    await invoke("workshop_open_recovery_pdf", {
      workspace: props.workspace,
      version: props.version,
    });
  } catch {
    pdfError.value = true;
  } finally {
    opening.value = false;
  }
}
</script>

<template>
  <form :id="form" class="recovery-key-form" @submit.prevent="emit('saved')">
    <div class="recovery-key-copy">
      <p v-if="replacing">{{ copy.recoveryReplacement }}</p>
      <template v-else>
        <p>{{ copy.recoveryEncryption }}</p>
        <p>{{ copy.recoveryAccess }}</p>
      </template>
      <p>{{ copy.recoveryStorage }}</p>
    </div>
    <div class="key-row">
      <code>{{ recoveryKey(version) }}</code>
      <SituateButton
        ref="pdfButton"
        size="small"
        variant="secondary"
        :busy="opening"
        @click="openPdf"
      >
        {{ native ? copy.openRecoveryKeyPdf : copy.downloadRecoveryKeyPdf }}
      </SituateButton>
    </div>
    <label :for="field">
      <SituateCheckbox :id="field" v-model="saved" required />
      {{ copy.recoveryKeySaved }}
    </label>
  </form>
  <SituateDialog
    v-if="pdfError"
    open
    :aria-labelledby="errorTitle"
    :aria-describedby="errorBody"
    @cancel.prevent="dismissPdfError"
  >
    <template #header
      ><h2 :id="errorTitle">{{ copy.recoveryPdfFailedTitle }}</h2></template
    >
    <p :id="errorBody">{{ copy.recoveryPdfFailedBody }}</p>
    <template #actions>
      <SituateButton size="small" autofocus @click="dismissPdfError">{{
        copy.closeManagementError
      }}</SituateButton>
    </template>
  </SituateDialog>
</template>

<style scoped>
.recovery-key-form {
  display: grid;
  align-items: start;
  gap: var(--situate-space-3);
}
.recovery-key-copy {
  display: grid;
  gap: var(--situate-space-3);
}
.recovery-key-form .recovery-key-copy p {
  margin: 0;
}
.key-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2);
}
.key-row code {
  flex: 1 1 auto;
  padding: var(--situate-space-3);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
  border: var(--situate-stroke-divider) solid var(--situate-control-line);
  overflow-wrap: anywhere;
}
.recovery-key-form label {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-block-size: var(--situate-target-min);
}
</style>
