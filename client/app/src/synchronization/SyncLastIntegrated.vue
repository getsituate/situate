<script setup lang="ts">
import { computed } from "vue";
import { formatDateTime, t } from "@situate/localization";
import { integratedTime, type ExchangeStatus } from "./exchange-status";

const props = defineProps<{ exchange?: ExchangeStatus | null }>();
const time = computed(() =>
  props.exchange ? integratedTime(props.exchange) : null,
);
</script>

<template>
  <p v-if="time" class="sync-time">
    {{ t("syncExchange.lastSynced") }}
    <time :datetime="time.toISOString()">{{ formatDateTime(time) }}</time>
  </p>
</template>

<style scoped>
.sync-time {
  color: var(--situate-muted);
  font-size: var(--situate-text-caption);
}
</style>
