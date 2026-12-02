<script setup lang="ts">
import { ref, useId } from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";

const props = defineProps<{
  enabled: boolean;
  availability: boolean | null;
  setEnabled: (enabled: boolean) => void;
}>();
const emit = defineEmits<{ close: [] }>();
const id = useId();
const failed = ref(false);
function toggle() {
  try {
    props.setEnabled(!props.enabled);
  } catch {
    failed.value = true;
  }
}
</script>

<template>
  <SituateDialog
    :open="true"
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="emit('close')"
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
      @click="toggle"
    >
      {{ t(enabled ? "syncPilot.disable" : "syncPilot.enable") }}
    </SituateButton>
    <p v-if="enabled" role="status">
      {{
        t(
          availability === null
            ? "syncPilot.checking"
            : availability
              ? "syncPilot.available"
              : "syncPilot.unavailable",
        )
      }}
    </p>
    <template #actions>
      <SituateButton variant="secondary" autofocus @click="emit('close')">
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
