<script setup lang="ts">
import { computed } from "vue";
import SettingsView from "../settings/SettingsView.vue";
import type { SettingsPage } from "../settings/model";
import SynchronizationView from "../synchronization/SynchronizationView.vue";
import {
  settingsDestination,
  settingsTarget,
  syncPageForTarget,
} from "../synchronization/pane-navigation";
import { currentTarget, type Pane } from "../tabs/model";
import type { GuideTarget } from "../user-guide/manual";
import type { Command, Simulation } from "./simulation";

const props = defineProps<{ state: Simulation; pane: Pane; active: boolean }>();
const emit = defineEmits<{
  command: [command: Command];
  plugins: [];
  gmailToggle: [enabled: boolean];
  openGuide: [target: GuideTarget, event: MouseEvent];
}>();
const target = computed(() => currentTarget(props.pane));
const destination = computed(() => settingsDestination(target.value));
const workspace = computed(() => props.state.snapshot.current);
const settings = computed(() => ({
  ...props.state.settings,
  page: destination.value?.page ?? "appearance",
  detail: !!destination.value?.page,
  ...(props.active ? {} : { dialog: null, setup: null, notice: "" }),
}));
const synchronization = computed(() => {
  if (
    !workspace.value ||
    (destination.value?.page !== "synchronization" &&
      destination.value?.page !== "situate-account")
  )
    return null;
  if (props.active && props.state.synchronization?.mode === "settings")
    return props.state.synchronization;
  return syncPageForTarget(target.value, workspace.value.id, props.state.sync);
});
function navigate(page: SettingsPage | null) {
  emit("command", {
    type: "tabs",
    action: { type: "open", id: props.pane.id, view: settingsTarget(page) },
  });
}
</script>

<template>
  <SettingsView
    v-if="workspace"
    class="settings-in-pane"
    :state="settings"
    pane-navigation
    synchronization-available
    :dictation="state.dictation"
    :updates="state.updates"
    :diagnostics="state.diagnostics"
    :gmail-enabled="state.plugins.gmailExperiment?.enabled"
    :mobile="state.snapshot.mobile"
    :platform="state.environment.profile"
    :workspace-name="workspace.name"
    :mac="
      state.environment.profile === 'mac' || state.environment.profile === 'ios'
    "
    navigation-id=""
    :navigation-open="false"
    :show-navigation="false"
    @navigate-page="navigate"
    @update:state="emit('command', { type: 'settings', state: $event })"
    @update-action="emit('command', { type: 'updates', action: $event })"
    @dictation-action="emit('command', { type: 'dictation', action: $event })"
    @diagnostics-action="
      emit('command', { type: 'diagnostics', action: $event })
    "
    @plugins="emit('plugins')"
    @gmail-toggle="emit('gmailToggle', $event)"
    @open-guide="(target, event) => emit('openGuide', target, event)"
  >
    <template #synchronization>
      <SynchronizationView
        v-if="synchronization"
        :page="synchronization"
        :active="active"
        :workspace="workspace"
        :known="state.snapshot.known"
        :store="state.sync"
        @action="
          emit('command', {
            type: 'sync-action',
            paneId: pane.id,
            action: $event,
          })
        "
      />
    </template>
  </SettingsView>
</template>

<style scoped>
.settings-in-pane {
  block-size: 100%;
}
</style>
