<script setup lang="ts">
import { computed, onBeforeUnmount, ref, useId, watch } from "vue";
import { t } from "@situate/localization";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncConflictReview from "./SyncConflictReview.vue";
import SyncSignIn from "./SyncSignIn.vue";
import SyncReconnect from "./SyncReconnect.vue";
import SyncLastIntegrated from "./SyncLastIntegrated.vue";
import {
  exchangeLabel,
  isStorageBlocked,
  workspaceExchange,
  type ExchangeStatus,
  type StorageBlockedPhase,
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
const error = ref<"pause" | "continue" | StorageBlockedPhase>();
const errorMessage = computed(() => {
  switch (error.value) {
    case "pause":
      return t("syncExchange.stopFailed");
    case "continue":
      return t("syncExchange.actionFailed");
    case "serviceStorageFull":
      return t("syncExchange.serviceStorageFull");
    case "localStorageFull":
      return t("syncExchange.localStorageFull");
    case "snapshotTooLarge":
      return t("syncExchange.snapshotTooLarge");
    default:
      return "";
  }
});
let operation = 0;
let check:
  | {
      ticket?: number;
      observedId: number;
      outcome?: ExchangeStatus["phase"];
    }
  | undefined;

function finishCheck() {
  if (!check || check.ticket === undefined) return;
  if (check.observedId > check.ticket) {
    check = undefined;
  } else if (check.observedId === check.ticket && check.outcome) {
    if (isStorageBlocked(check.outcome)) error.value = check.outcome;
    check = undefined;
  }
}

watch([() => props.scope, () => props.exchange.bindingId], () => {
  operation++;
  check = undefined;
  error.value = undefined;
  busy.value = false;
});
watch(
  () => props.exchange,
  ({ checkId, phase }) => {
    if (!check) return;
    if (phase === "paused") {
      check = undefined;
      return;
    }
    if (checkId === null || checkId < check.observedId) return;
    if (checkId > check.observedId) {
      check.observedId = checkId;
      check.outcome = undefined;
    }
    // Status can arrive before IPC returns the ticket, and retries can reuse it.
    if (phase !== "checking") check.outcome ??= phase;
    finishCheck();
  },
);
onBeforeUnmount(() => {
  operation++;
});

async function run(action: "resume" | "syncNow" | "pause", email?: string) {
  if (busy.value) return;
  const request = ++operation;
  const { scope } = props;
  const { bindingId, checkId } = props.exchange;
  const current = () =>
    operation === request &&
    props.scope === scope &&
    props.exchange.bindingId === bindingId;
  check = action === "syncNow" ? { observedId: checkId ?? 0 } : undefined;
  busy.value = true;
  signIn.value = false;
  confirmStop.value = false;
  try {
    const reply = await workspaceExchange(
      scope,
      action === "resume" ? { action, email } : { action },
    );
    if (!current()) return;
    if (
      reply.scope !== scope ||
      (reply.status && reply.status.bindingId !== bindingId)
    ) {
      check = undefined;
      return;
    }
    if (
      !reply.status ||
      (action === "pause" && reply.status.phase !== "paused")
    )
      throw new Error();
    if (check) {
      const ticket = reply.status.checkId;
      if (ticket === null || ticket <= (checkId ?? 0)) check = undefined;
      else {
        check.ticket = ticket;
        finishCheck();
      }
    }
  } catch {
    if (current()) {
      check = undefined;
      error.value = action === "pause" ? "pause" : "continue";
    }
  } finally {
    if (current()) busy.value = false;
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
      v-else-if="
        exchange.phase === 'unavailable' || isStorageBlocked(exchange.phase)
      "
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
    :scope="scope"
    @close="signIn = false"
    @continue="run('resume', $event)"
  />
  <ErrorDialog
    :open="!!error"
    :message="errorMessage"
    @dismiss="error = undefined"
  />
</template>
