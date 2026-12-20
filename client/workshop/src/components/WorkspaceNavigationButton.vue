<script setup lang="ts">
import { inject } from "vue";
import { SituateIcon, SituateIconButton } from "../ui";
import AttentionDot from "./AttentionDot.vue";
import { workspaceNavigationNotice } from "./workspace-navigation";

defineProps<{ label: string; unreadDescription?: string }>();
const notice = inject(workspaceNavigationNotice, undefined);
</script>

<template>
  <SituateIconButton
    class="workspace-navigation-button"
    :class="{ 'has-attention': notice }"
    :label="label"
    :aria-description="
      [unreadDescription, notice].filter(Boolean).join(' ') || undefined
    "
  >
    <SituateIcon name="menu" />
    <AttentionDot v-if="notice" />
  </SituateIconButton>
</template>

<style scoped>
.has-attention {
  position: relative;
}
</style>
