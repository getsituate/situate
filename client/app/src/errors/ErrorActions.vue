<script setup lang="ts">
import { t } from "@situate/localization";
import type { SyncProblem } from "../diagnostics/sync";
import { SituateButton } from "@situate/ui";
import { captureIncident, openIncident, type FailureBoundary } from "./runtime";
const props = defineProps<{
  boundary: FailureBoundary;
  error?: unknown;
  syncProblem?: SyncProblem;
  scope?: string;
}>();
function open(page: "report" | "repair", event: MouseEvent) {
  // WebKit doesn't focus a clicked button for the dialog to return to.
  if (event.currentTarget instanceof HTMLElement)
    event.currentTarget.focus({ preventScroll: true });
  const incident = captureIncident(
    props.boundary,
    props.error,
    props.scope,
    false,
    props.syncProblem,
  );
  openIncident(incident, page);
}
</script>
<template>
  <span class="error-actions">
    <SituateButton
      variant="ghost"
      size="small"
      @click="open('report', $event)"
      >{{ t("errorRecovery.report") }}</SituateButton
    >
    <SituateButton
      variant="ghost"
      size="small"
      @click="open('repair', $event)"
      >{{ t("errorRecovery.repair") }}</SituateButton
    >
  </span>
</template>
<style scoped>
.error-actions {
  display: inline-flex;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
}
</style>
