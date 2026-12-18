<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { t } from "@situate/localization";
import type { ImageContent } from "../../ai/contracts";
import {
  attachmentImageSource,
  attachmentPreviewSource,
  fileImagePreview,
} from "../../ai/attachment-runtime";

const props = defineProps<{
  scope: string;
  image: ImageContent;
  name?: string;
}>();
const preview = computed(() => fileImagePreview(props.image.data));
const source = ref("");
const failed = ref(false);
watch(
  [() => props.scope, () => props.image.data, () => props.image.mimeType],
  async (_value, _previous, cleanup) => {
    let current = true;
    let resolved = "";
    cleanup(() => {
      current = false;
      if (resolved.startsWith("blob:")) URL.revokeObjectURL(resolved);
    });
    source.value = "";
    failed.value = false;
    try {
      resolved = await (preview.value
        ? attachmentPreviewSource(props.scope, preview.value.target)
        : attachmentImageSource(props.scope, props.image));
      if (!current) {
        if (resolved.startsWith("blob:")) URL.revokeObjectURL(resolved);
        return;
      }
      source.value = resolved;
    } catch {
      if (current) failed.value = true;
    }
  },
  { immediate: true },
);
</script>

<template>
  <figure class="chat-image">
    <img
      v-if="source && !failed"
      :src="source"
      :alt="name || preview?.name || t('chat.image')"
      loading="lazy"
      @error="failed = true"
    />
    <p v-if="failed" role="status">{{ t("chat.attachmentUnavailable") }}</p>
    <figcaption
      v-if="name || (failed && preview)"
      data-localization-content="user"
    >
      {{ name || preview?.name }}
    </figcaption>
  </figure>
</template>

<style scoped>
.chat-image {
  margin: var(--situate-space-3) 0;
  min-width: 0;
}
img {
  display: block;
  max-width: 100%;
  max-height: 480px;
  object-fit: contain;
  border-radius: var(--situate-radius-inset);
}
figcaption,
p {
  margin: 5px 0;
  font-size: var(--situate-text-caption);
  color: var(--situate-muted);
  overflow-wrap: anywhere;
}
</style>
