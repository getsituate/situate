<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { t, type MessageKey } from "@situate/localization";
import { SituateButton, SituateDisclosure } from "@situate/ui";
import { syncDetails, type SyncProblem } from "../diagnostics/sync";
import ErrorActions from "../errors/ErrorActions.vue";
import ErrorDialog from "../errors/ErrorDialog.vue";

const props = defineProps<{
  scope: string;
  problem: SyncProblem;
  code: MessageKey;
}>();
const details = computed(() => syncDetails(props.problem, true));
const copied = ref(false);
const failed = ref(false);
const copying = ref(false);
watch(details, () => {
  copied.value = false;
});
async function copy() {
  if (copying.value) return;
  const text = details.value;
  copying.value = true;
  copied.value = false;
  try {
    await navigator.clipboard.writeText(text);
    copied.value = text === details.value;
  } catch {
    failed.value = true;
  } finally {
    copying.value = false;
  }
}
</script>

<template>
  <div class="sync-problem">
    <SituateDisclosure :label="t('errorRecovery.details')">
      <pre data-localization-content="user">{{ details }}</pre>
      <SituateButton
        size="small"
        variant="secondary"
        :disabled="copying"
        @click="copy"
      >
        {{ t("syncProblem.copy") }}
      </SituateButton>
      <span role="status">{{ copied ? t("syncProblem.copied") : "" }}</span>
    </SituateDisclosure>
    <ErrorActions
      boundary="synchronization"
      :scope="scope"
      :error="code"
      :sync-problem="problem"
    />
  </div>
  <ErrorDialog
    :open="failed"
    :message="t('syncProblem.copyFailed')"
    @dismiss="failed = false"
  />
</template>

<style scoped>
.sync-problem {
  min-width: 0;
}
.sync-problem pre {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  user-select: text;
  font-size: var(--situate-text-caption);
}
.sync-problem [role="status"] {
  margin-inline-start: var(--situate-space-2);
}
</style>
