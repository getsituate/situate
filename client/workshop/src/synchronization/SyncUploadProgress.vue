<script setup lang="ts">
import { computed } from "vue";
import { SituateProgress } from "../ui";
import copy from "../localization/en.synchronization.json";
import type { UploadProgress } from "./model";

const props = defineProps<{
  progress: UploadProgress;
  paused?: boolean;
  descriptionId?: string;
}>();
const megabytes = new Intl.NumberFormat("en", {
  style: "unit",
  unit: "megabyte",
  unitDisplay: "short",
});
const volume = computed(() =>
  copy.uploadVolume
    .replace("{uploaded}", megabytes.format(props.progress.uploadedMegabytes))
    .replace("{total}", megabytes.format(props.progress.totalMegabytes)),
);
</script>

<template>
  <div class="sync-upload-progress" :class="{ 'is-paused': paused }">
    <SituateProgress
      :label="copy.uploadProgress"
      :value="progress.uploadedMegabytes"
      :max="progress.totalMegabytes"
      :aria-valuetext="volume"
    />
    <span :id="descriptionId" class="sync-upload-volume">{{ volume }}</span>
  </div>
</template>

<style scoped>
.sync-upload-progress {
  display: grid;
  gap: var(--situate-space-1);
}
.sync-upload-volume {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
  font-variant-numeric: tabular-nums;
}
.is-paused {
  --situate-accent-strong: var(--situate-muted);
}
.is-paused :deep(.situate-progress-fill) {
  transition: none;
}
</style>
