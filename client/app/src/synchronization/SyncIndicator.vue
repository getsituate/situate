<script setup lang="ts">
import { computed, ref, useId, useTemplateRef, watch } from "vue";
import { t } from "@situate/localization";
import {
  SituateButton,
  SituateIcon,
  SituateIconButton,
  SituateMenu,
} from "@situate/ui";
import SyncUploadProgress from "./SyncUploadProgress.vue";
import SyncLastIntegrated from "./SyncLastIntegrated.vue";
import { exchangeNeedsAttention } from "./exchange-status";
import type { SetupSnapshot } from "./setup";
import { syncStatusLabel } from "./status-label";

const props = defineProps<{ sync: SetupSnapshot }>();
const emit = defineEmits<{ settings: [] }>();
const anchor = useTemplateRef<InstanceType<typeof SituateIconButton>>("anchor");
const id = useId();
const open = ref(false);
const attention = computed(
  () =>
    props.sync.status === "previousUnavailable" ||
    props.sync.transfer?.state === "attention" ||
    (!!props.sync.exchange && exchangeNeedsAttention(props.sync.exchange)),
);
const label = computed(() => syncStatusLabel(props.sync));
watch(attention, (needsAttention) => {
  if (needsAttention) open.value = false;
});
function settings() {
  open.value = false;
  emit("settings");
}
function activate() {
  if (attention.value) settings();
  else open.value = !open.value;
}
</script>

<template>
  <SituateIconButton
    ref="anchor"
    :label="t('syncIndicator.label', { status: label })"
    :title="label"
    :show-tooltip="!open"
    :aria-description="attention ? t('syncIndicator.settings') : undefined"
    :aria-haspopup="attention ? undefined : 'menu'"
    :aria-expanded="attention ? undefined : open"
    :aria-controls="open ? id : undefined"
    :class="{ 'sync-attention': attention }"
    @click="activate"
    @keydown.down.prevent="activate"
  >
    <SituateIcon
      :name="
        attention
          ? 'sync-attention'
          : sync.transfer?.state === 'working' ||
              sync.exchange?.phase === 'checking'
            ? 'sync-transfer'
            : 'sync-cloud'
      "
    />
  </SituateIconButton>
  <SituateMenu
    v-if="open"
    :id="id"
    :anchor="anchor?.element"
    :open="open"
    :label="t('syncIndicator.details')"
    class="sync-indicator-menu"
    @close="open = false"
  >
    <div class="sync-indicator-detail">
      <p :id="`${id}-state`">{{ label }}</p>
      <SyncUploadProgress
        v-if="sync.transfer?.state === 'working'"
        :progress="sync.transfer.progress"
      />
      <SyncLastIntegrated :exchange="sync.exchange" />
    </div>
    <SituateButton
      variant="plain"
      role="menuitem"
      tabindex="-1"
      :aria-describedby="`${id}-state`"
      @click="settings"
    >
      {{ t("syncIndicator.settings") }}
      <SituateIcon name="forward" />
    </SituateButton>
  </SituateMenu>
</template>

<style scoped>
.sync-attention {
  color: var(--situate-ink);
}
.sync-indicator-menu {
  inline-size: min(15rem, calc(100vw - 2 * var(--situate-space-3)));
}
.sync-indicator-detail {
  display: grid;
  gap: var(--situate-space-2);
  padding: var(--situate-space-2) var(--situate-space-3);
}
.sync-indicator-detail p {
  margin: 0;
}
</style>
