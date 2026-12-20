<script setup lang="ts">
import { computed } from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateInfoButton } from "@situate/ui";
import { guideTarget } from "../user-guide/guide";

const topics = {
  overview: () => ({
    label: t("syncHelp.overviewTitle"),
    text: t("syncHelp.overviewText"),
    section: "turn-on-sync",
  }),
  activity: () => ({
    label: t("syncHelp.overviewTitle"),
    text: t("syncHelp.activityText"),
    section: "check-sync-status",
  }),
  interrupted: () => ({
    label: t("syncSetup.interruptedInfo"),
    text: t("syncSetup.interruptedHelp"),
    section: "turn-on-sync",
  }),
  devices: () => ({
    label: t("syncHelp.devicesTitle"),
    text: t("syncPairing.findByName", {
      account: props.email || t("syncHelp.sameAccount"),
    }),
    section: "connect-another-device",
  }),
  recovery: () => ({
    label: t("syncHelp.recoveryTitle"),
    text: t("syncReplacement.help"),
    section: "recovery-key",
  }),
  management: () => ({
    label: t("syncHelp.managementTitle"),
    text: t("syncHelp.managementText"),
    section: "manage-synchronization",
  }),
  restart: () => ({
    label: t("syncHelp.restartTitle"),
    text: t("syncRestart.help"),
    section: "recover-synchronization",
  }),
} as const;
const props = defineProps<{
  topic: keyof typeof topics;
  email?: string;
  restart?: boolean;
}>();
const help = computed(() => topics[props.topic]());
const emit = defineEmits<{
  navigate: [ReturnType<typeof guideTarget>];
  restart: [];
}>();

function openGuide(section: string, close: () => void) {
  close();
  emit(
    "navigate",
    guideTarget({ article: "synchronize-a-workspace", section }),
  );
}
</script>

<template>
  <SituateInfoButton :label="help.label" :text="help.text">
    <template #actions="{ close }">
      <SituateButton
        variant="ghost"
        size="small"
        @click="openGuide(help.section, close)"
        >{{ t("syncHelp.openGuide") }}</SituateButton
      >
      <SituateButton
        v-if="restart"
        variant="ghost"
        size="small"
        @click="
          close();
          emit('restart');
        "
        >{{ t("syncRestart.action") }}</SituateButton
      >
    </template>
  </SituateInfoButton>
</template>
