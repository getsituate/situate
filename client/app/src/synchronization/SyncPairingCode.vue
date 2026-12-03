<script setup lang="ts">
import { t } from "@situate/localization";

defineProps<{ code: string }>();
</script>

<template>
  <div class="pairing-verification">
    <span>{{ t("syncPairing.code") }}</span>
    <code class="pairing-code" dir="ltr" data-localization-content="user">{{
      code
    }}</code>
  </div>
</template>

<style scoped>
.pairing-verification {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-1);
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
}
.pairing-code {
  max-inline-size: 100%;
  padding: var(--situate-space-2) var(--situate-space-4);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
  font-family: var(--situate-font-mono);
  font-size: var(--situate-text-lead);
  letter-spacing: 0.06em;
  overflow-wrap: anywhere;
}
</style>
