<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog, SituateTextarea } from "@situate/ui";
import { nextTick, ref, shallowRef, useId } from "vue";
import ErrorDialog from "../errors/ErrorDialog.vue";

interface Preview {
  token: string;
  details: { events: unknown[]; incidents: unknown[] };
}

const id = useId();
const trigger = ref<InstanceType<typeof SituateButton>>();
const heading = ref<HTMLElement>();
const preview = shallowRef<Preview>();
const description = ref("");
const busy = ref(false);
const sent = ref(false);
const error = ref<"prepare" | "send">();
let submissionId: string | undefined;

async function open() {
  if (busy.value) return;
  busy.value = true;
  try {
    preview.value = await invoke<Preview>("diagnostic_report_preview");
  } catch {
    error.value = "prepare";
  } finally {
    busy.value = false;
  }
}

async function close() {
  if (busy.value) return;
  preview.value = undefined;
  sent.value = false;
  edit("");
  await nextTick();
  trigger.value?.element?.focus();
}

function edit(value: string | number) {
  description.value = String(value);
  submissionId = undefined;
}

async function send() {
  if (busy.value || !preview.value || sent.value) return;
  busy.value = true;
  try {
    submissionId ??= crypto.randomUUID();
    await invoke("diagnostic_report_send", {
      token: preview.value.token,
      id: submissionId,
      description: description.value,
    });
    sent.value = true;
    await nextTick();
    heading.value?.focus();
  } catch {
    error.value = "send";
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <SituateButton
    ref="trigger"
    variant="secondary"
    :busy="busy && !preview"
    @click="open"
  >
    {{ t("diagnostics.reportBug") }}
  </SituateButton>
  <SituateDialog
    v-if="preview"
    open
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="close"
  >
    <template #header>
      <h3 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{ t(sent ? "diagnostics.sent" : "diagnostics.reportBug") }}
      </h3>
    </template>
    <p v-if="sent" role="status">{{ t("diagnostics.thanks") }}</p>
    <template v-else>
      <label :for="`${id}-description`">{{
        t("diagnostics.description")
      }}</label>
      <SituateTextarea
        :id="`${id}-description`"
        autofocus
        rows="4"
        maxlength="4000"
        :model-value="description"
        :readonly="busy"
        @update:model-value="edit"
      />
      <p>{{ t("diagnostics.sharing") }}</p>
      <p
        v-if="
          !preview.details.events.length && !preview.details.incidents.length
        "
      >
        {{ t("diagnostics.noLogs") }}
      </p>
      <details>
        <summary>{{ t("diagnostics.review") }}</summary>
        <pre
          data-dialog-document
          data-localization-content="user"
          tabindex="0"
          >{{ JSON.stringify(preview.details, null, 2) }}</pre>
      </details>
    </template>
    <template #actions>
      <SituateButton v-if="sent" @click="close">{{
        t("errorRecovery.close")
      }}</SituateButton>
      <template v-else>
        <SituateButton variant="secondary" :disabled="busy" @click="close">{{
          t("diagnostics.cancel")
        }}</SituateButton>
        <SituateButton :busy="busy" @click="send">{{
          t("diagnostics.send")
        }}</SituateButton>
      </template>
    </template>
  </SituateDialog>
  <ErrorDialog
    v-if="error"
    open
    :message="
      t(
        error === 'prepare'
          ? 'diagnostics.prepareFailed'
          : 'diagnostics.sendFailed',
      )
    "
    @dismiss="error = undefined"
  />
</template>

<style scoped>
textarea {
  width: 100%;
  margin-top: var(--situate-space-2);
}
summary {
  cursor: pointer;
  font-weight: 600;
}
pre {
  max-height: 28dvh;
  overflow: auto;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  margin: var(--situate-space-2) 0 0;
  padding: var(--situate-space-3);
  border-radius: var(--situate-radius-inset);
  background: var(--situate-paper);
  font-size: var(--situate-text-caption);
}
</style>
