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
import { SituateButton, SituateDialog, SituateLoading } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncIdentity from "./SyncIdentity.vue";
import SyncPairingCode from "./SyncPairingCode.vue";
import SyncSignIn from "./SyncSignIn.vue";
import { deviceLabel } from "./display-names";
import { syncPairing } from "./pairing";
import { usePairingAttempt } from "./usePairingAttempt";

const props = defineProps<{ scope: string; workspace: string }>();
type Choice = { offer: number[]; after: number[] | null; hostname: string };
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
const {
  phase,
  code,
  busy,
  opening,
  error,
  active,
  begin,
  cancelOpening,
  advance,
} = usePairingAttempt("grantSent", (result) => {
  if (result !== "admitted") outcome.value = result;
});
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
    if (value === "comparing" || value === "waitingForPeer")
      heading.value?.focus();
  },
  { flush: "post" },
);

async function inbox(address: string, after: number[] | null = null) {
  if (loading.value) return;
  const alreadyOpen = open.value;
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
        hostname: deviceLabel(offer.requester, reply),
        after,
      })),
    );
    next.value = reply.next;
  } catch (cause) {
    if (alive) {
      if (!alreadyOpen) open.value = false;
      error.value = typeof cause === "string" ? cause : "syncPairing.failed";
    }
  } finally {
    loading.value = false;
  }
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
  if (working.value && !opening.value) return;
  cancelOpening();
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
  <section
    v-if="enrolled"
    class="settings-group"
    :aria-labelledby="`${id}-section`"
  >
    <header class="pairing-heading">
      <h3 :id="`${id}-section`">{{ t("syncPairing.connectTitle") }}</h3>
      <slot name="help" />
    </header>
    <div class="pairing-controls">
      <SituateButton
        ref="trigger"
        variant="secondary"
        size="small"
        :disabled="working"
        @click="signIn = true"
        >{{ t("syncPairing.reviewRequests") }}</SituateButton
      >
    </div>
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
      <SyncIdentity
        v-if="phase !== 'waitingForPeer'"
        kind="device"
        :name="selected.hostname"
      />
      <template v-if="phase === 'comparing'">
        <p>{{ t("syncPairing.compareGuidance") }}</p>
        <SyncPairingCode v-if="code" :code="code" />
      </template>
      <SituateLoading
        v-else-if="opening || phase !== 'idle'"
        class="pairing-wait"
        pending
        immediate
        placement="inline"
        :label="
          phase === 'waitingForPeer'
            ? t('syncPairing.waitingForConfirmation', {
                device: selected.hostname,
              })
            : t(
                opening
                  ? 'syncPairing.openingRequest'
                  : 'syncPairing.waitingForDevice',
              )
        "
      />
    </template>
    <template v-else>
      <p v-if="loading" role="status">{{ t("workspace.working") }}</p>
      <p v-if="choices.length">{{ t("syncPairing.matchRequest") }}</p>
      <ul v-if="choices.length" class="pairing-requests">
        <li v-for="choice in choices" :key="choice.offer.join(',')">
          <SyncIdentity kind="device" :name="choice.hostname" />
          <SituateButton
            variant="secondary"
            :aria-label="
              t('syncPairing.reviewDevice', { device: choice.hostname })
            "
            :disabled="working"
            @click="review(choice)"
            >{{ t("syncPairing.reviewRequest") }}</SituateButton
          >
        </li>
      </ul>
      <template v-if="!choices.length && !next">
        <p v-if="!loading && !error">{{ t("syncPairing.noRequests") }}</p>
        <SituateButton
          variant="secondary"
          :busy="loading"
          @click="inbox(email)"
          >{{ t("syncPairing.checkRequests") }}</SituateButton
        >
      </template>
      <SituateButton
        v-if="next"
        variant="secondary"
        :disabled="working"
        @click="inbox(email, next)"
        >{{ t("syncPairing.moreRequests") }}</SituateButton
      >
    </template>
    <template #actions>
      <SituateButton
        variant="secondary"
        :disabled="working && !opening"
        @click="close"
        >{{
          t(active ? "syncPairing.declineDevice" : "workspace.close")
        }}</SituateButton
      >
      <SituateButton
        v-if="phase === 'comparing'"
        :busy="busy"
        @click="advance('confirmMatch')"
        >{{ t("syncPairing.approveDevice") }}</SituateButton
      >
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="
      error = '';
      if (!active && !outcome) selected = undefined;
    "
  />
</template>

<style scoped>
.pairing-heading {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
}
.pairing-controls {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-4);
  margin-block-start: var(--situate-space-2);
}
.pairing-wait {
  margin-block-start: var(--situate-space-3);
}
.pairing-requests {
  display: grid;
  padding: 0;
  margin: 0;
  list-style: none;
}
.pairing-requests li + li {
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
.pairing-requests li {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-2);
  padding-block: var(--situate-space-3);
}
</style>
