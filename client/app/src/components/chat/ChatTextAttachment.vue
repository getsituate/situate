<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog, SituateIcon } from "@situate/ui";
import { ref, useId, watch } from "vue";
import ErrorDialog from "../../errors/ErrorDialog.vue";
import type { AttachmentRef } from "../../ai/queue-runtime";

const props = defineProps<{
  scope?: string;
  attachment: AttachmentRef;
}>();
const titleId = useId();
const text = ref("");
const open = ref(false);
const failed = ref(false);
const errorOpen = ref(false);
const retrying = ref(false);
let read: (() => Promise<string>) | undefined;

async function loadPreview(target: () => Promise<string>, reveal: boolean) {
  try {
    const value = await target();
    if (read !== target) return;
    text.value = value;
    failed.value = false;
    if (reveal && value) open.value = true;
  } catch {
    if (read !== target) return;
    failed.value = true;
    if (reveal) errorOpen.value = true;
  } finally {
    if (read === target) retrying.value = false;
  }
}

function openPreview(event: MouseEvent) {
  // WebKit can open the dialog without focusing the button that invoked it.
  (event.currentTarget as HTMLButtonElement).focus({ preventScroll: true });
  if (text.value) {
    open.value = true;
  } else if (read && !retrying.value) {
    retrying.value = true;
    void loadPreview(read, true);
  }
}

watch(
  [
    () => props.scope,
    () => props.attachment.id,
    () => props.attachment.mimeType,
  ],
  ([scope, id, mimeType], _, cleanup) => {
    text.value = "";
    open.value = false;
    failed.value = false;
    errorOpen.value = false;
    retrying.value = false;
    if (!scope || mimeType !== "text/plain") return;
    read = () =>
      invoke<string>("ai_attachment_preview", {
        scope,
        target: { kind: "textAttachment", id },
      });
    cleanup(() => {
      read = undefined;
    });
    void loadPreview(read, false);
  },
  { immediate: true },
);
</script>

<template>
  <template v-if="text || failed">
    <SituateButton
      variant="plain"
      class="reference-open"
      :busy="retrying"
      @click="openPreview"
    >
      <span class="draft-file">
        <SituateIcon name="notes" />
        <span data-localization-content="user">{{ attachment.name }}</span>
      </span>
    </SituateButton>
    <SituateDialog
      :open="open"
      :aria-labelledby="titleId"
      @cancel.prevent="open = false"
    >
      <template #header
        ><h2 :id="titleId" data-localization-content="user">
          {{ attachment.name }}
        </h2></template
      >
      <pre class="attachment-text" data-localization-content="user">{{
        text
      }}</pre>
      <template #actions>
        <SituateButton autofocus @click="open = false">{{
          t("settings.ai.dismiss")
        }}</SituateButton>
      </template>
    </SituateDialog>
  </template>
  <slot v-else />
  <ErrorDialog
    :open="errorOpen"
    :message="t('chat.attachmentUnavailable')"
    @dismiss="errorOpen = false"
  />
</template>

<style scoped>
.attachment-text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
</style>
