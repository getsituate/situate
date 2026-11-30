<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog, SituateIcon } from "@situate/ui";
import { ref, useId, watch } from "vue";
import type { AttachmentRef } from "../../ai/queue-runtime";

const props = defineProps<{
  scope?: string;
  attachment: AttachmentRef;
}>();
const titleId = useId();
const text = ref("");
const open = ref(false);
watch(
  [
    () => props.scope,
    () => props.attachment.id,
    () => props.attachment.mimeType,
  ],
  async ([scope, id, mimeType], _, cleanup) => {
    let current = true;
    cleanup(() => {
      current = false;
    });
    text.value = "";
    open.value = false;
    if (!scope || mimeType !== "text/plain") return;
    const value = await invoke<string>("ai_attachment_preview", {
      scope,
      target: { kind: "textAttachment", id },
    }).catch(() => "");
    if (current) text.value = value;
  },
  { immediate: true },
);
</script>

<template>
  <template v-if="text">
    <SituateButton variant="plain" class="reference-open" @click="open = true">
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
</template>

<style scoped>
.attachment-text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
</style>
