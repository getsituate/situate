<script setup lang="ts">
import { inject } from "vue";
import { openInNewTabKey } from "../../layout/tab-navigation";
import {
  guideNavigationKey,
  type GuideViewTarget,
} from "../../user-guide/guide";

const props = defineProps<{
  href: string;
  text: string;
  target: GuideViewTarget;
}>();
const navigateGuide = inject(guideNavigationKey, undefined);
const openInNewTab = inject(openInNewTabKey, undefined);
</script>

<template>
  <a
    :href="href"
    @click.prevent="navigateGuide?.(props.target)"
    @auxclick.prevent="
      (event) => {
        if (event.button === 1) openInNewTab?.(props.target);
      }
    "
    >{{ text }}</a
  >
</template>
