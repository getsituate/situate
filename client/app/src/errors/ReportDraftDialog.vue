<script setup lang="ts">
import { computed, nextTick, ref, useId } from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog, SituateTextarea } from "@situate/ui";
import { openRecoveryEmail } from "./native";
import { DESCRIPTION_LIMIT, REPORT_RECIPIENT, REPORT_SUBJECT } from "./report";

const props = defineProps<{ format: (description: string) => string }>();
const emit = defineEmits<{ close: [] }>();
const id = useId();
const description = ref("");
const draft = ref<{ body: string; opened: boolean }>();
const busy = ref(false);
const title = ref<HTMLElement>();
const input = ref<InstanceType<typeof SituateTextarea>>();
const reportControl = ref<InstanceType<typeof SituateTextarea>>();
const body = computed(() => props.format(description.value));
function close() {
  if (!busy.value) emit("close");
}
async function openDraft() {
  if (busy.value) return;
  const preview = body.value;
  busy.value = true;
  try {
    const opened = await openRecoveryEmail(preview);
    draft.value = { body: preview, opened };
    await nextTick();
    title.value?.focus();
  } finally {
    busy.value = false;
  }
}
async function back() {
  draft.value = undefined;
  await nextTick();
  input.value?.focus();
}
</script>

<template>
  <SituateDialog open :aria-labelledby="`${id}-title`" @cancel.prevent="close">
    <template #header>
      <h3 :id="`${id}-title`" ref="title" tabindex="-1">
        {{ t(draft ? "errorRecovery.mailTitle" : "errorRecovery.reportTitle") }}
      </h3>
    </template>
    <p v-if="draft">
      {{
        t(
          draft.opened
            ? "errorRecovery.mailBody"
            : "errorRecovery.mailUnavailable",
        )
      }}
    </p>
    <dl class="report-envelope">
      <dt>{{ t("diagnostics.to") }}</dt>
      <dd>{{ REPORT_RECIPIENT }}</dd>
      <dt>{{ t("diagnostics.subject") }}</dt>
      <dd>{{ REPORT_SUBJECT }}</dd>
    </dl>
    <template v-if="!draft">
      <label :for="`${id}-description`">{{
        t("errorRecovery.description")
      }}</label>
      <SituateTextarea
        :id="`${id}-description`"
        ref="input"
        :model-value="description"
        :readonly="busy"
        :maxlength="DESCRIPTION_LIMIT"
        autofocus
        rows="2"
        @update:model-value="description = String($event)"
      />
      <h4>{{ t("errorRecovery.reportText") }}</h4>
      <pre
        class="report-preview"
        data-dialog-document
        data-localization-content="user"
        >{{ body }}</pre>
    </template>
    <template v-else>
      <label :for="`${id}-body`">{{ t("errorRecovery.reportText") }}</label>
      <SituateTextarea
        :id="`${id}-body`"
        ref="reportControl"
        readonly
        :model-value="draft.body"
        rows="8"
      />
      <SituateButton variant="secondary" @click="reportControl?.select()">{{
        t("errorRecovery.select")
      }}</SituateButton>
    </template>
    <template #actions>
      <template v-if="draft">
        <SituateButton variant="secondary" @click="back">{{
          t("errorRecovery.back")
        }}</SituateButton>
        <SituateButton @click="close">{{
          t("errorRecovery.close")
        }}</SituateButton>
      </template>
      <template v-else>
        <SituateButton variant="secondary" :disabled="busy" @click="close">{{
          t("diagnostics.cancel")
        }}</SituateButton>
        <SituateButton :busy="busy" @click="openDraft">{{
          t("errorRecovery.email")
        }}</SituateButton>
      </template>
    </template>
  </SituateDialog>
</template>

<style scoped>
.report-envelope {
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  gap: var(--situate-space-1) var(--situate-space-3);
  margin: 0 0 var(--situate-space-4);
}
.report-envelope dt {
  color: var(--situate-muted);
}
.report-envelope dd {
  margin: 0;
}
label + textarea {
  width: 100%;
  margin-top: var(--situate-space-2);
}
.report-preview {
  margin: 0;
  padding: var(--situate-space-3);
  border-radius: var(--situate-radius-inset);
  background: var(--situate-paper);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font-size: var(--situate-text-caption);
}
</style>
