<script setup lang="ts">
import { t } from "@situate/localization";
import { SituateIcon } from "@situate/ui";

defineProps<{ code: string }>();
</script>

<template>
  <div class="pairing-verification">
    <SituateIcon name="shield" />
    <span>
      {{ t("syncPairing.code") }}
      <code class="pairing-code" dir="ltr" data-localization-content="user">{{
        code
      }}</code>
    </span>
  </div>
</template>

<style scoped>
.pairing-verification {
  display: flex;
  align-items: flex-start;
  align-self: start;
  gap: var(--situate-space-3);
  max-inline-size: 100%;
  padding: var(--situate-space-3) var(--situate-space-4);
  border-radius: var(--situate-radius-control);
  background: var(--situate-accent-soft, var(--situate-lilac));
  font-size: var(--situate-text-small);
}
.pairing-code {
  display: block;
  font-family: var(--situate-font-mono);
  font-size: var(--situate-text-lead);
  font-weight: var(--situate-weight-emphasis);
  overflow-wrap: anywhere;
}
</style>
