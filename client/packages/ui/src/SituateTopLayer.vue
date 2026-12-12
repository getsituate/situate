<script setup lang="ts">
import { onMounted, ref, watch } from "vue";

defineOptions({ inheritAttrs: false });
const props = defineProps<{ host: HTMLElement }>();
const surface = ref<HTMLElement>();

function show() {
  const element = surface.value;
  if (element && !element.matches(":popover-open")) element.showPopover();
}

onMounted(show);
watch(() => props.host, show, { flush: "post" });
</script>

<template>
  <Teleport :to="host">
    <div ref="surface" popover="manual" v-bind="$attrs">
      <slot />
    </div>
  </Teleport>
</template>
