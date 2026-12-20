<script setup lang="ts">
import copy from "../localization/en.synchronization.json";

defineProps<{ code: string }>();
</script>

<template>
  <div class="pairing-verification">
    <span>{{ copy.pairingCodeLabel }}</span>
    <code class="pairing-code" dir="ltr">{{ code }}</code>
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
  display: block;
  max-inline-size: 100%;
  box-sizing: border-box;
  padding: var(--situate-space-2) var(--situate-space-4);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
  font-family: var(--situate-font-mono);
  font-size: var(--situate-text-lead);
  font-weight: var(--situate-weight-emphasis);
  letter-spacing: 0.06em;
  font-variant-numeric: tabular-nums;
  overflow-wrap: anywhere;
}
</style>
