<script setup lang="ts">
import { onBeforeUnmount, ref, useId } from "vue";
import { t } from "@situate/localization";
import { SituateButton } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncSignIn from "./SyncSignIn.vue";
import SyncLastIntegrated from "./SyncLastIntegrated.vue";
import {
  exchangeLabel,
  workspaceExchange,
  type ExchangeStatus,
} from "./exchange-status";

const props = defineProps<{ scope: string; exchange: ExchangeStatus }>();
const id = useId();
const signIn = ref(false);
const busy = ref(false);
const error = ref(false);
let active = true;
onBeforeUnmount(() => {
  active = false;
});

async function run(action: "resume" | "syncNow", email?: string) {
  if (busy.value) return;
  busy.value = true;
  signIn.value = false;
  try {
    const reply = await workspaceExchange(
      props.scope,
      action === "resume" ? { action, email } : { action },
    );
    if (reply.scope !== props.scope || !reply.status) throw new Error();
  } catch {
    if (active) error.value = true;
  } finally {
    if (active) busy.value = false;
  }
}
</script>

<template>
  <section class="settings-group" :aria-labelledby="`${id}-status`">
    <h3 :id="`${id}-status`">{{ exchangeLabel(exchange) }}</h3>
    <SyncLastIntegrated :exchange="exchange" />
    <p v-if="exchange.phase === 'reconciliationRequired'">
      {{ t("syncExchange.reconciliationHelp") }}
    </p>
    <p v-else-if="exchange.phase === 'unavailable'">
      {{ t("syncExchange.unavailableHelp") }}
    </p>
    <SituateButton
      v-if="exchange.phase === 'signInRequired'"
      size="small"
      :disabled="busy"
      @click="signIn = true"
    >
      {{ t("syncPilot.signIn") }}
    </SituateButton>
    <SituateButton
      v-else-if="exchange.phase === 'paused'"
      size="small"
      :disabled="busy"
      @click="run('resume')"
    >
      {{ t("syncExchange.resume") }}
    </SituateButton>
    <SituateButton
      v-else-if="exchange.phase === 'unavailable'"
      size="small"
      :disabled="busy"
      @click="run('syncNow')"
    >
      {{ t("syncExchange.checkAgain") }}
    </SituateButton>
  </section>
  <SyncSignIn
    v-if="signIn"
    setup
    @close="signIn = false"
    @continue="run('resume', $event)"
  />
  <ErrorDialog
    :open="error"
    :message="t('syncExchange.actionFailed')"
    @dismiss="error = false"
  />
</template>
