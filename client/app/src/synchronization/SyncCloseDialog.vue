<script setup lang="ts">
import { useId } from "vue";
import { SituateButton, SituateDialog, SituateProgress } from "@situate/ui";
import { t } from "@situate/localization";
import type { Transfer } from "./setup";

defineProps<{
  phase: "checking" | "choice" | "waiting";
  transfer: Transfer | null;
}>();
const emit = defineEmits<{ choose: [choice: "wait" | "keep" | "close"] }>();
const id = useId();
</script>

<template>
  <SituateDialog
    :open="true"
    :aria-labelledby="`${id}-title`"
    :aria-describedby="`${id}-reason`"
    @cancel.prevent="emit('choose', 'keep')"
  >
    <template #header>
      <h2 :id="`${id}-title`">
        {{
          t(
            phase === "checking"
              ? "syncClose.checking"
              : phase === "waiting"
                ? "syncClose.waiting"
                : transfer
                  ? "syncClose.pending"
                  : "syncSetup.published",
          )
        }}
      </h2>
    </template>
    <p :id="`${id}-reason`" role="status">
      {{
        t(
          !transfer
            ? "syncSetup.publishedHelp"
            : transfer.state === "working"
              ? "syncClose.uploading"
              : transfer.capacity
                ? "syncClose.capacity"
                : "syncClose.interrupted",
        )
      }}
    </p>
    <SituateProgress
      v-if="transfer?.state === 'working'"
      :label="t('syncSetup.uploadProgress')"
      :value="transfer.progress?.uploaded"
      :max="transfer.progress?.total"
    />
    <p v-if="phase !== 'checking' && transfer">
      {{ t("syncClose.keepLocal") }}
    </p>
    <template #actions>
      <SituateButton
        variant="secondary"
        autofocus
        @click="emit('choose', 'keep')"
        >{{ t("syncClose.keepOpen") }}</SituateButton
      >
      <SituateButton
        v-if="phase !== 'checking'"
        variant="secondary"
        @click="emit('choose', 'close')"
        >{{ t("syncClose.closeNow") }}</SituateButton
      >
      <SituateButton
        v-if="phase === 'choice' && transfer"
        @click="emit('choose', 'wait')"
        >{{ t("syncClose.keepWaiting") }}</SituateButton
      >
    </template>
  </SituateDialog>
</template>
