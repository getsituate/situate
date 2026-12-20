<script setup lang="ts">
import { ref, useId } from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";

const props = defineProps<{
  enabled: boolean;
  setEnabled: (enabled: boolean) => Promise<void>;
}>();
const emit = defineEmits<{ close: [] }>();
const id = useId();
const failed = ref(false);
const saving = ref(false);
async function toggle() {
  if (saving.value) return;
  saving.value = true;
  try {
    await props.setEnabled(!props.enabled);
  } catch {
    failed.value = true;
  } finally {
    saving.value = false;
  }
}
function close() {
  if (!saving.value) emit("close");
}
</script>

<template>
  <SituateDialog
    :open="true"
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="close"
  >
    <template #header>
      <h2 :id="`${id}-title`">{{ t("syncPilot.experimentalFeatures") }}</h2>
    </template>
    <h3>{{ t("syncPilot.title") }}</h3>
    <p :id="`${id}-disclosure`">{{ t("syncPilot.disclosure") }}</p>
    <p>{{ t("syncPilot.accountOnly") }}</p>
    <SituateButton
      variant="secondary"
      :aria-describedby="`${id}-disclosure`"
      :disabled="saving"
      @click="toggle"
    >
      {{ t(enabled ? "syncPilot.disable" : "syncPilot.enable") }}
    </SituateButton>
    <p v-if="saving || enabled" role="status">
      {{ t(saving ? "workspace.working" : "syncPilot.available") }}
    </p>
    <template #actions>
      <SituateButton
        variant="secondary"
        autofocus
        :disabled="saving"
        @click="close"
      >
        {{ t("workspace.close") }}
      </SituateButton>
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="failed"
    :message="t('syncPilot.saveFailed')"
    @dismiss="failed = false"
  />
</template>
