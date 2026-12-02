<script setup lang="ts">
import { computed, ref, useId, useTemplateRef, watch } from "vue";
import {
  SituateButton,
  SituateIcon,
  SituateIconButton,
  SituateMenu,
  type IconName,
} from "../ui";
import copy from "../localization/en.synchronization.json";
import AttentionDot from "../components/AttentionDot.vue";
import SyncUploadProgress from "./SyncUploadProgress.vue";
import {
  uploadLabel,
  indicatorLabel,
  needsSyncAttention,
  type SyncIndicatorState,
} from "./indicator";

const props = defineProps<SyncIndicatorState>();
const emit = defineEmits<{ review: [] }>();
const anchor = useTemplateRef<InstanceType<typeof SituateIconButton>>("anchor");
const popupId = useId();
const open = ref(false);
const attention = computed(() => needsSyncAttention(props.status));
const label = computed(
  () =>
    (props.upload && uploadLabel(props.status)) || indicatorLabel(props.status),
);
const dateFormat = new Intl.DateTimeFormat("en", {
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});
const lastSync = computed(() => {
  if (props.lastSyncedAt === undefined) return null;
  const date = new Date(props.lastSyncedAt);
  return { iso: date.toISOString(), label: dateFormat.format(date) };
});
const icon = computed<IconName>(() =>
  attention.value
    ? "sync-attention"
    : props.status === "idle"
      ? "sync-current"
      : props.status === "sending"
        ? "sync-transfer"
        : "sync-offline",
);
const action = computed(() =>
  props.status === "conflict"
    ? copy.reviewSyncConflicts
    : props.status === "limit"
      ? copy.reviewStorageLimit
      : copy.openSyncSettings,
);
watch(attention, (needsAttention) => {
  if (needsAttention) open.value = false;
});
function review() {
  open.value = false;
  anchor.value?.focus({ preventScroll: true });
  emit("review");
}
</script>

<template>
  <SituateIconButton
    ref="anchor"
    :label="copy.syncIndicatorName.replace('{status}', label)"
    :title="label"
    :class="{ 'needs-attention': attention }"
    :show-tooltip="!open"
    :aria-haspopup="attention ? undefined : 'menu'"
    :aria-expanded="attention ? undefined : open"
    :aria-controls="open ? popupId : undefined"
    :aria-description="attention ? action : undefined"
    @click="attention ? review() : (open = !open)"
  >
    <SituateIcon :name="icon" />
    <AttentionDot v-if="attention" />
  </SituateIconButton>
  <SituateMenu
    v-if="open"
    :id="popupId"
    :anchor="anchor?.element"
    :open="open"
    :label="copy.syncDetails"
    style="inline-size: 15rem"
    @close="open = false"
  >
    <div role="group" :aria-labelledby="`${popupId}-state`">
      <div class="sync-details-state" aria-hidden="true">
        <p :id="`${popupId}-state`" class="sync-details-label">{{ label }}</p>
        <SyncUploadProgress
          v-if="upload"
          class="sync-details-progress"
          :progress="upload"
          :paused="status !== 'sending'"
          :description-id="`${popupId}-upload`"
        />
        <p
          v-else-if="lastSync"
          :id="`${popupId}-last-sync`"
          class="sync-details-time"
        >
          {{ copy.lastSynced }}
          <time :datetime="lastSync.iso">{{ lastSync.label }}</time>
        </p>
      </div>
      <SituateButton
        variant="plain"
        role="menuitem"
        tabindex="-1"
        :aria-describedby="
          upload
            ? `${popupId}-upload`
            : lastSync
              ? `${popupId}-last-sync`
              : undefined
        "
        @click="review"
      >
        {{ copy.openSyncSettings }}
        <SituateIcon name="forward" />
      </SituateButton>
    </div>
  </SituateMenu>
</template>

<style scoped>
.situate-icon-button.needs-attention {
  position: relative;
  color: var(--situate-ink);
}
.sync-details-state {
  display: grid;
  gap: var(--situate-space-1);
  padding: var(--situate-space-2) var(--situate-space-3);
  overflow-wrap: anywhere;
}
.sync-details-state p {
  margin: 0;
}
.sync-details-label {
  font-weight: var(--situate-weight-emphasis);
}
.sync-details-progress {
  margin-block-start: var(--situate-space-1);
}
.sync-details-time {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
}
</style>
