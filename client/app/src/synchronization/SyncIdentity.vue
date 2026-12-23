<script setup lang="ts">
import { computed } from "vue";
import { SituateIcon } from "@situate/ui";

const props = defineProps<{
  kind: "workspace" | "device";
  name: string;
  detail?: string;
}>();

const icon = computed(() => {
  if (props.kind === "workspace") return "workspace";
  const family = /^(iPhone|iPad)(?: · [0-9A-Z]{4})?(?:$| \()/u.exec(
    props.name,
  )?.[1];
  if (family === "iPhone") return "smartphone";
  if (family === "iPad") return "tablet";
  return "computer";
});
</script>

<template>
  <span class="sync-identity">
    <span class="sync-identity-icon">
      <SituateIcon :name="icon" />
    </span>
    <span class="sync-identity-text">
      <span
        class="sync-identity-name"
        dir="auto"
        data-localization-content="user"
        >{{ name }}</span
      >
      <span v-if="detail" class="sync-identity-detail">{{ detail }}</span>
    </span>
  </span>
</template>

<style scoped>
.sync-identity {
  display: inline-flex;
  align-items: center;
  gap: var(--situate-space-3);
  min-inline-size: 0;
  text-align: start;
  white-space: normal;
  overflow-wrap: anywhere;
}
.sync-identity-icon {
  display: grid;
  place-items: center;
  flex: none;
  inline-size: 2.25rem;
  block-size: 2.25rem;
  border-radius: var(--situate-radius-control);
  background: var(--situate-accent-soft, var(--situate-lilac));
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.sync-identity-text {
  display: grid;
}
.sync-identity-name {
  font-weight: var(--situate-weight-emphasis);
}
.sync-identity-detail {
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
}
</style>
