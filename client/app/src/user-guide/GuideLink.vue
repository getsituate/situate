<script setup lang="ts">
import { computed, inject, ref } from "vue";
import { SituateButton } from "@situate/ui";
import { guideLinkTarget, guideNavigationKey, type GuideLinkId } from "./guide";

const props = defineProps<{ destination: GuideLinkId }>();
const emit = defineEmits<{ opening: []; opened: [] }>();
const navigation = inject(guideNavigationKey, undefined);
const available = computed(() => !!navigation?.value);
const busy = ref(false);

async function open() {
  const navigate = navigation?.value;
  if (!navigate || busy.value) return;
  busy.value = true;
  try {
    emit("opening");
    if (await navigate(guideLinkTarget(props.destination))) emit("opened");
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <SituateButton v-if="available" type="button" :busy="busy" @click="open">
    <slot />
  </SituateButton>
</template>
