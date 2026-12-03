<script setup lang="ts">
import { t } from "@situate/localization";
import { fullReference } from "./pairing-references";

defineProps<{ copy?: string; device?: string; request?: string }>();
</script>

<template>
  <dl class="pairing-references">
    <template v-if="copy">
      <dt>{{ t("syncPairing.copyReference") }}</dt>
      <dd>
        <code dir="ltr" data-localization-content="user">{{
          fullReference(copy)
        }}</code>
      </dd>
    </template>
    <template v-if="device">
      <dt>{{ t("syncPairing.deviceReference") }}</dt>
      <dd>
        <code dir="ltr" data-localization-content="user">{{
          fullReference(device)
        }}</code>
      </dd>
    </template>
    <template v-if="request">
      <dt>{{ t("syncPairing.requestReference") }}</dt>
      <dd>
        <code dir="ltr" data-localization-content="user">{{
          fullReference(request)
        }}</code>
      </dd>
    </template>
  </dl>
</template>

<style scoped>
.pairing-references {
  display: grid;
  gap: var(--situate-space-1);
  font-size: var(--situate-text-small);
}
dd {
  margin: 0 0 var(--situate-space-1);
  overflow-wrap: anywhere;
}
</style>
