<script setup lang="ts">
import { onBeforeUnmount, ref, useId } from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncConflictReview from "./SyncConflictReview.vue";
import SyncSignIn from "./SyncSignIn.vue";
import SyncReconnect from "./SyncReconnect.vue";
import SyncLastIntegrated from "./SyncLastIntegrated.vue";
import {
  exchangeLabel,
  workspaceExchange,
  type ExchangeStatus,
} from "./exchange-status";

const props = defineProps<{
  scope: string;
  workspaceName: string;
  exchange: ExchangeStatus;
}>();
const id = useId();
const signIn = ref(false);
const confirmStop = ref(false);
const busy = ref(false);
const error = ref<"pause" | "continue">();
let active = true;
onBeforeUnmount(() => {
  active = false;
});

async function run(action: "resume" | "syncNow" | "pause", email?: string) {
  if (busy.value) return;
  busy.value = true;
  signIn.value = false;
  confirmStop.value = false;
  try {
    const reply = await workspaceExchange(
      props.scope,
      action === "resume" ? { action, email } : { action },
    );
    if (
      reply.scope !== props.scope ||
      reply.status?.bindingId !== props.exchange.bindingId ||
      (action === "pause" && reply.status.phase !== "paused")
    )
      throw new Error();
  } catch {
    if (active) error.value = action === "pause" ? "pause" : "continue";
  } finally {
    if (active) busy.value = false;
  }
}
</script>

<template>
  <section class="settings-group" :aria-labelledby="`${id}-status`">
    <h3 :id="`${id}-status`">{{ exchangeLabel(exchange) }}</h3>
    <SyncLastIntegrated :exchange="exchange" />
    <div v-if="exchange.preservedFiles?.length" role="status">
      <p>{{ t("syncExchange.versionsKept") }}</p>
      <ul>
        <li v-for="entry in exchange.preservedFiles" :key="entry.copy">
          {{ t("syncExchange.preservedPair", entry) }}
        </li>
      </ul>
    </div>
    <p v-if="exchange.phase === 'reconciliationRequired'">
      {{ t("syncExchange.reconciliationHelp") }}
    </p>
    <p v-else-if="exchange.phase === 'unavailable'">
      {{ t("syncExchange.unavailableHelp") }}
    </p>
    <SyncConflictReview
      v-if="exchange.phase === 'reconciliationRequired'"
      :key="exchange.bindingId"
      :scope="scope"
      :binding-id="exchange.bindingId"
      :check-id="exchange.checkId"
    />
    <SituateButton
      v-if="exchange.phase === 'signInRequired'"
      size="small"
      :disabled="busy"
      @click="signIn = true"
    >
      {{ t("syncPilot.signIn") }}
    </SituateButton>
    <SyncReconnect
      v-else-if="exchange.phase === 'paused'"
      :scope="scope"
      :workspace-name="workspaceName"
    />
    <SituateButton
      v-else-if="exchange.phase === 'unavailable'"
      size="small"
      :disabled="busy"
      @click="run('syncNow')"
    >
      {{ t("syncExchange.checkAgain") }}
    </SituateButton>
    <SituateButton
      v-if="exchange.phase !== 'paused'"
      variant="secondary"
      size="small"
      :disabled="busy"
      @click="confirmStop = true"
    >
      {{ t("syncExchange.stop") }}
    </SituateButton>
  </section>
  <SituateDialog
    :open="confirmStop"
    :aria-labelledby="`${id}-stop`"
    :aria-describedby="`${id}-stop-effect`"
    @cancel.prevent="confirmStop = false"
  >
    <template #header>
      <h2 :id="`${id}-stop`">{{ t("syncExchange.stopTitle") }}</h2>
    </template>
    <div :id="`${id}-stop-effect`">
      <p>
        <strong>{{ workspaceName }}</strong>
      </p>
      <p>{{ t("syncExchange.stopEffect") }}</p>
      <p v-if="exchange.knownPending">{{ t("syncExchange.stopPending") }}</p>
    </div>
    <template #actions>
      <SituateButton variant="secondary" autofocus @click="confirmStop = false">
        {{ t("navigation.cancel") }}
      </SituateButton>
      <SituateButton @click="run('pause')">
        {{ t("syncExchange.stopConfirm") }}
      </SituateButton>
    </template>
  </SituateDialog>
  <SyncSignIn
    v-if="signIn"
    setup
    @close="signIn = false"
    @continue="run('resume', $event)"
  />
  <ErrorDialog
    :open="!!error"
    :message="
      error === 'pause'
        ? t('syncExchange.stopFailed')
        : t('syncExchange.actionFailed')
    "
    @dismiss="error = undefined"
  />
</template>
