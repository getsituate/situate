<script setup lang="ts">
import { nextTick, ref, useId, watch } from "vue";
import { SituateButton } from "../ui";
import copy from "../localization/en.synchronization.json";
import type { SyncAction, SyncRemote } from "./model";

const props = defineProps<{ remote: SyncRemote }>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const id = useId();
const heading = ref<HTMLElement>();
const announcement = ref("");
watch(
  () => props.remote.devices.slice(),
  async (devices, previous) => {
    const removed = previous.find((device) => !devices.includes(device));
    if (!removed || removed === "This device") return;
    announcement.value = copy.deviceAccessRemoved.replace("{device}", removed);
    await nextTick();
    heading.value?.focus({ preventScroll: true });
  },
);
function revoke(device: string, event: MouseEvent) {
  announcement.value = "";
  (event.currentTarget as HTMLElement).focus();
  emit("action", {
    type: "confirm",
    confirmation: { kind: "revoke", device, remoteId: props.remote.id },
  });
}
</script>

<template>
  <section class="sync-devices" :aria-labelledby="id">
    <h3 :id="id" ref="heading" tabindex="-1">{{ copy.devicesWithAccess }}</h3>
    <ul v-if="remote.devices.length" class="device-list">
      <li
        v-for="device in remote.devices"
        :key="device"
        class="setting-row device-row"
      >
        <span>{{
          device === "This device" ? copy.currentDevice : device
        }}</span>
        <SituateButton
          v-if="device !== 'This device'"
          variant="ghost"
          size="small"
          :aria-label="copy.removeDeviceAccessFor.replace('{device}', device)"
          @click="revoke(device, $event)"
          >{{ copy.removeDeviceAccess }}</SituateButton
        >
      </li>
    </ul>
    <p v-else class="settings-section-help">{{ copy.noDevicesWithAccess }}</p>
    <span role="status" class="sr-only">{{ announcement }}</span>
  </section>
</template>

<style scoped>
.device-list {
  list-style: none;
  margin: 0;
  padding: 0;
}
.device-row {
  flex-wrap: wrap;
  gap: var(--situate-space-2) var(--situate-space-3);
  padding-block: var(--situate-space-2);
}
.device-row span {
  min-inline-size: 0;
  overflow-wrap: anywhere;
}
.sync-devices h3:focus {
  outline: none;
}
</style>
