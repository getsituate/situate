<script setup lang="ts">
import {
  computed,
  onBeforeUnmount,
  onMounted,
  ref,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import { localizeError, t } from "@situate/localization";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncPairingCode from "./SyncPairingCode.vue";
import SyncPairingReferences from "./SyncPairingReferences.vue";
import SyncSignIn from "./SyncSignIn.vue";
import { requestReference, shortReference } from "./pairing-references";
import { syncPairing } from "./pairing";
import { usePairingAttempt } from "./usePairingAttempt";

const props = defineProps<{ scope: string; workspace: string }>();
type Choice = { offer: number[]; after: number[] | null; requester: string };
const id = useId();
const trigger = useTemplateRef<InstanceType<typeof SituateButton>>("trigger");
const heading = useTemplateRef<HTMLElement>("heading");
const signIn = ref(false);
const open = ref(false);
const loading = ref(false);
const email = ref("");
const choices = ref<Choice[]>([]);
const selected = ref<Choice>();
const next = ref<number[] | null>(null);
const enrolled = ref<{ copy: string; device: string }>();
const outcome = ref<"grantSent" | "declined">();
let alive = true;
onBeforeUnmount(() => {
  alive = false;
});
const { phase, code, busy, error, active, begin, advance } = usePairingAttempt(
  "grantSent",
  (result) => {
    if (result !== "admitted") outcome.value = result;
  },
);
onMounted(async () => {
  try {
    const reply = await syncPairing({
      action: "references",
      scope: props.scope,
    });
    if (alive && reply.kind === "references") enrolled.value = reply;
  } catch (cause) {
    if (
      alive &&
      (cause === "syncPairing.referencesBusy" || cause === "syncPairing.failed")
    )
      error.value = cause;
  }
});
const working = computed(() => loading.value || busy.value);
watch(
  phase,
  (value) => {
    if (value === "comparing") heading.value?.focus();
  },
  { flush: "post" },
);

async function inbox(address: string, after: number[] | null = null) {
  if (loading.value) return;
  if (!after) {
    choices.value = [];
    next.value = null;
    selected.value = undefined;
    outcome.value = undefined;
  }
  email.value = address;
  signIn.value = false;
  loading.value = open.value = true;
  try {
    const reply = await syncPairing({
      action: "inbox",
      email: address,
      scope: props.scope,
      after,
    });
    if (!alive) return;
    if (reply.kind !== "offers") throw new Error();
    choices.value.push(
      ...reply.offers.map((offer) => ({
        offer: offer.attempt,
        requester: offer.requester,
        after,
      })),
    );
    next.value = reply.next;
  } catch (cause) {
    if (alive)
      error.value = typeof cause === "string" ? cause : "syncPairing.failed";
  } finally {
    loading.value = false;
  }
}

function deviceSuffix(choice: Choice) {
  return shortReference(
    choice.requester,
    choices.value.map((row) => row.requester),
  );
}
function requestSuffix(choice: Choice) {
  return shortReference(
    requestReference(choice.offer),
    choices.value.map((row) => requestReference(row.offer)),
  );
}

function review(choice: Choice) {
  selected.value = choice;
  return begin({
    action: "join",
    email: email.value,
    scope: props.scope,
    offer: choice.offer,
    after: choice.after,
  });
}

function close() {
  if (working.value) return;
  if (active.value) {
    void advance("decline");
    return;
  }
  open.value = signIn.value = false;
  email.value = "";
  choices.value = [];
  selected.value = undefined;
  trigger.value?.focus();
}
</script>

<template>
  <section v-if="enrolled" class="settings-group">
    <h3>{{ t("syncPairing.referencesTitle") }}</h3>
    <SyncPairingReferences :copy="enrolled.copy" :device="enrolled.device" />
    <p>{{ t("syncPairing.shareReferences") }}</p>
    <SituateButton ref="trigger" variant="secondary" @click="signIn = true">{{
      t("syncPairing.reviewRequests")
    }}</SituateButton>
  </section>
  <SyncSignIn
    v-if="signIn"
    setup
    :scope="scope"
    @close="close"
    @continue="inbox($event)"
  />
  <SituateDialog
    v-if="open"
    :open="open"
    :aria-labelledby="`${id}-title`"
    @cancel.prevent="close"
  >
    <template #header>
      <h2 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{
          t(
            selected
              ? "syncPairing.approverTitle"
              : "syncPairing.requestsTitle",
          )
        }}
      </h2>
    </template>
    <template v-if="outcome">
      <p role="status">
        {{
          t(
            outcome === "grantSent"
              ? "syncPairing.grantSent"
              : "syncPairing.requestDeclined",
          )
        }}
      </p>
    </template>
    <template v-else-if="selected">
      <p>{{ t("syncPairing.approverDescription", { workspace }) }}</p>
      <SyncPairingReferences
        :device="selected.requester"
        :request="requestReference(selected.offer)"
      />
      <template v-if="phase === 'comparing'">
        <p>{{ t("syncPairing.compareGuidance") }}</p>
        <SyncPairingCode v-if="code" :code="code" />
      </template>
      <p v-else-if="phase !== 'idle'" role="status">
        {{
          t(
            phase === "waitingForCode"
              ? "syncPairing.waitingForDevice"
              : "syncPairing.waitingForApproval",
          )
        }}
      </p>
    </template>
    <template v-else>
      <p v-if="loading" role="status">{{ t("workspace.working") }}</p>
      <p v-if="choices.length">{{ t("syncPairing.matchRequest") }}</p>
      <ul v-if="choices.length" class="pairing-requests">
        <li v-for="choice in choices" :key="choice.offer.join(',')">
          <span>{{
            t("syncPairing.requestFromReference", {
              device: deviceSuffix(choice),
              request: requestSuffix(choice),
            })
          }}</span>
          <SituateButton
            variant="secondary"
            :aria-label="
              t('syncPairing.reviewDevice', {
                device: deviceSuffix(choice),
                request: requestSuffix(choice),
              })
            "
            :disabled="working"
            @click="review(choice)"
            >{{ t("syncPairing.reviewRequest") }}</SituateButton
          >
        </li>
      </ul>
      <p v-if="!loading && !choices.length && !next && !error">
        {{ t("syncPairing.noRequests") }}
      </p>
      <SituateButton
        v-if="next"
        variant="secondary"
        :disabled="working"
        @click="inbox(email, next)"
        >{{ t("syncPairing.moreRequests") }}</SituateButton
      >
    </template>
    <template #actions>
      <SituateButton variant="secondary" :disabled="working" @click="close">{{
        t(active ? "syncPairing.declineDevice" : "workspace.close")
      }}</SituateButton>
      <SituateButton
        v-if="phase === 'comparing'"
        :disabled="working"
        @click="advance('confirmMatch')"
        >{{ t("syncPairing.approveDevice") }}</SituateButton
      >
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="error = ''"
  />
</template>

<style scoped>
.pairing-requests {
  padding: 0;
  list-style: none;
}
.pairing-requests li {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-2);
}
</style>
