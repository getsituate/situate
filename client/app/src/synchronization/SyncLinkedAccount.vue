<script setup lang="ts">
import { t } from "@situate/localization";
import { SituateIcon } from "@situate/ui";
import type { ExchangeStatus } from "./exchange-status";
import SyncLastIntegrated from "./SyncLastIntegrated.vue";

defineProps<{ email?: string; exchange?: ExchangeStatus }>();
</script>

<template>
  <div v-if="email" class="sync-linked-account">
    <SituateIcon name="account" />
    <p>
      <span class="sr-only">{{ t("syncPilot.account") }}</span>
      <bdi data-localization-content="user">{{ email }}</bdi>
    </p>
    <SyncLastIntegrated v-if="exchange" :exchange="exchange" />
  </div>
  <SyncLastIntegrated v-else-if="exchange" :exchange="exchange" />
</template>

<style scoped>
.sync-linked-account {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: var(--situate-space-1) var(--situate-space-2);
  overflow-wrap: anywhere;
}
.sync-linked-account p {
  grid-column: 2;
  margin: 0;
}
</style>
