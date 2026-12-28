<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { t } from "@situate/localization";
import {
  SituateButton,
  SituateDialog,
  SituateDisclosure,
  SituateTextarea,
} from "@situate/ui";
import { nextTick, onMounted, ref, shallowRef, useId } from "vue";
import ErrorDialog from "../errors/ErrorDialog.vue";
import {
  availableDescriptionLength,
  reportDescription,
} from "../errors/report";

interface Preview {
  token: string;
  details: { events: unknown[]; incidents: unknown[] };
}

const props = defineProps<{ evidence?: string }>();
const emit = defineEmits<{ close: []; prepareFailed: [] }>();
const description = defineModel<string>({ default: "" });
const evidence = props.evidence;
const descriptionLimit = availableDescriptionLength(evidence);
const id = useId();
const heading = ref<HTMLElement>();
const preview = shallowRef<Preview>();
const sending = ref(false);
const sent = ref(false);
const error = ref<"prepare" | "send">();
let submissionId: string | undefined;

onMounted(async () => {
  try {
    preview.value = await invoke<Preview>("diagnostic_report_preview");
  } catch {
    error.value = "prepare";
  }
});

function close() {
  if (sending.value) return;
  if (sent.value) description.value = "";
  emit("close");
}

function dismissError() {
  if (error.value === "prepare") emit("prepareFailed");
  else error.value = undefined;
}

function edit(value: string | number) {
  description.value = String(value);
  submissionId = undefined;
}

async function send() {
  if (sending.value || !preview.value || sent.value) return;
  sending.value = true;
  try {
    submissionId ??= crypto.randomUUID();
    await invoke("diagnostic_report_send", {
      token: preview.value.token,
      id: submissionId,
      description: reportDescription(description.value, evidence),
    });
    sent.value = true;
    await nextTick();
    heading.value?.focus();
  } catch {
    error.value = "send";
  } finally {
    sending.value = false;
  }
}
</script>

<template>
  <SituateDialog open :aria-labelledby="`${id}-title`" @cancel.prevent="close">
    <template #header>
      <h3 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{
          t(
            sent
              ? "diagnostics.sent"
              : evidence
                ? "errorRecovery.reportTitle"
                : "diagnostics.reportBug",
          )
        }}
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
        :rows="evidence ? 2 : 4"
        :maxlength="descriptionLimit"
        :model-value="description"
        :readonly="sending || !preview"
        @update:model-value="edit"
      />
      <p>{{ t("diagnostics.sharing") }}</p>
      <p
        v-if="
          preview &&
          !evidence &&
          !preview.details.events.length &&
          !preview.details.incidents.length
        "
      >
        {{ t("diagnostics.noLogs") }}
      </p>
      <SituateDisclosure
        v-if="preview"
        :label="t(evidence ? 'errorRecovery.details' : 'diagnostics.review')"
      >
        <pre v-if="evidence" tabindex="0" data-localization-content="user">{{
          evidence
        }}</pre>
        <SituateTextarea
          readonly
          :rows="evidence ? 5 : 10"
          class="report-details"
          :aria-label="t('diagnostics.technical')"
          :model-value="JSON.stringify(preview.details, null, 2)"
        />
      </SituateDisclosure>
    </template>
    <template #actions>
      <SituateButton v-if="sent" @click="close">{{
        t("errorRecovery.close")
      }}</SituateButton>
      <template v-else>
        <SituateButton variant="secondary" :disabled="sending" @click="close">{{
          t(evidence ? "errorRecovery.cancel" : "diagnostics.cancel")
        }}</SituateButton>
        <SituateButton :busy="sending || !preview" @click="send">{{
          t(preview ? "diagnostics.send" : "diagnostics.preparing")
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
    @dismiss="dismissError"
  />
</template>

<style scoped>
textarea {
  width: 100%;
  margin-top: var(--situate-space-2);
}
pre {
  max-height: 15dvh;
  overflow: auto;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.report-details {
  max-height: 28dvh;
}
pre,
.report-details {
  font-family: var(--situate-font-mono);
  font-size: var(--situate-text-caption);
}
</style>
