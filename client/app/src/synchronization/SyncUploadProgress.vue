<script setup lang="ts">
import { computed } from "vue";
import { formatNumber, t } from "@situate/localization";
import { SituateProgress } from "@situate/ui";
import type { UploadProgress } from "./setup";

const props = defineProps<{
  progress?: UploadProgress | null;
  paused?: boolean;
}>();
const volume = computed(() => {
  if (!props.progress || props.progress.total <= 0) return undefined;
  const { uploaded, total } = props.progress;
  const megabytes = (bytes: number) =>
    formatNumber(bytes / 1_000_000, undefined, { maximumFractionDigits: 2 });
  return t("syncSetup.uploadVolume", {
    percent: Math.floor((uploaded * 100) / total),
    uploaded: megabytes(uploaded),
    total: megabytes(total),
  });
});
</script>

<template>
  <div class="sync-upload-progress" :class="{ paused }">
    <SituateProgress
      :label="t('syncSetup.uploadProgress')"
      :value="volume ? progress?.uploaded : undefined"
      :max="progress?.total"
      :aria-valuetext="volume"
    />
    <p v-if="volume">{{ volume }}</p>
  </div>
</template>

<style scoped>
.sync-upload-progress {
  display: grid;
  gap: var(--situate-space-1);
}
p {
  margin: 0;
  color: var(--situate-muted);
  font-variant-numeric: tabular-nums;
  font-size: var(--situate-text-caption);
}
.paused {
  --situate-accent-strong: var(--situate-muted);
}
.paused :deep(.situate-progress-fill) {
  transition: none;
}
</style>
