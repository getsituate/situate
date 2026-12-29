<script setup lang="ts">
import { useId } from "vue";
import { SituateButton, SituateDialog, SituateProgress } from "@situate/ui";
import { t } from "@situate/localization";
import type { Transfer } from "./setup";
import {
  checkMessage,
  isFailedCheck,
  type ExchangeStatus,
} from "./exchange-status";

defineProps<{
  phase: "checking" | "choice" | "waiting";
  transfer?: Transfer;
  exchange?: ExchangeStatus;
  unavailable: boolean;
}>();
const emit = defineEmits<{ choose: [choice: "wait" | "keep" | "close"] }>();
const id = useId();

function exchangeReason({ phase }: ExchangeStatus) {
  if (phase === "signInRequired") return t("syncClose.exchangeSignIn");
  if (phase === "reconciliationRequired") return t("syncClose.exchangeReview");
  if (phase === "paused") return t("syncClose.exchangePaused");
  if (phase === "unavailable") return t("syncClose.exchangeUnavailable");
  if (isFailedCheck(phase)) return checkMessage(phase);
  return t("syncClose.exchangeChecking");
}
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
            unavailable
              ? "syncClose.checkUnavailable"
              : phase === "checking"
                ? "syncClose.checking"
                : exchange
                  ? phase === "waiting"
                    ? "syncClose.exchangeWaiting"
                    : "syncClose.exchangePending"
                  : phase === "waiting"
                    ? "syncClose.waiting"
                    : "syncClose.pending",
          )
        }}
      </h2>
    </template>
    <p :id="`${id}-reason`" role="status">
      {{
        unavailable
          ? t("syncClose.exchangeKeepLocal")
          : exchange
            ? exchangeReason(exchange)
            : t(
                transfer?.state === "working"
                  ? "syncClose.uploading"
                  : transfer?.state === "waitingForReplies"
                    ? "syncSetup.uploadAfterReplies"
                    : transfer?.capacity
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
    <p v-if="!unavailable && phase !== 'checking'">
      {{ t(exchange ? "syncClose.exchangeKeepLocal" : "syncClose.keepLocal") }}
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
        v-if="!unavailable && phase === 'choice'"
        @click="emit('choose', 'wait')"
        >{{ t("syncClose.keepWaiting") }}</SituateButton
      >
    </template>
  </SituateDialog>
</template>
