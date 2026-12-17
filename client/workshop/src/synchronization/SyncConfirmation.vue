<script setup lang="ts">
import { computed, ref, useId, watch } from "vue";
import { SituateButton, SituateDialog } from "../ui";
import copy from "../localization/en.synchronization.json";
import { sessionLabel } from "./sessions";
import SyncCodeForm from "./SyncCodeForm.vue";
import {
  type SyncAction,
  type SyncPage,
  type SyncRemote,
  type SyncStatus,
  type SyncStore,
} from "./model";

const props = defineProps<{
  page: SyncPage;
  store: SyncStore;
  remote?: SyncRemote;
  workspaceName?: string;
  status?: SyncStatus;
  canDownloadCopy?: boolean;
}>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const title = useId();
const scope = useId();
const effect = useId();
const codeForm = useId();
const heading = ref<HTMLHeadingElement>();
const issueId = useId();
const issueTextId = useId();
const kind = computed(() => props.page.confirmation?.kind);
const copyDeletion = computed(() =>
  props.page.confirmation?.kind === "delete-copy"
    ? props.page.confirmation
    : null,
);
const challengeCode = computed(() => {
  const verification = copyDeletion.value?.verification;
  return typeof verification === "object" ? verification?.code : undefined;
});
const deleteVerified = computed(() =>
  copyDeletion.value
    ? copyDeletion.value.verification === "verified"
    : props.page.deleteVerified,
);
const isDeletion = computed(
  () => kind.value === "delete-copy" || kind.value === "delete-account",
);
watch(
  [challengeCode, deleteVerified],
  ([code, verified]) => {
    if (copyDeletion.value && (code || verified)) heading.value?.focus();
  },
  { flush: "post" },
);
const session = computed(() =>
  props.page.confirmation?.kind === "end-session"
    ? props.page.confirmation
    : null,
);
const labels = {
  stop: [copy.stopSyncTitle, copy.stopSyncAction],
  "use-local": [copy.keepLocalTitle, copy.keepLocalAction],
  "delete-copy": [copy.deleteSyncCopyTitle, copy.deleteSyncCopy],
  "sign-out": [copy.signOutEverywhereTitle, copy.signOutEverywhere],
  "delete-account": [copy.deleteAccountTitle, copy.deleteAccount],
  "end-session": [copy.endSessionTitle, copy.endSession],
} as const;
const accountCopies = computed(() =>
  props.store.remotes.filter(({ account }) => account === props.page.account),
);
const actionIssue = computed(() => {
  if (props.page.problem === "restart-verification-expired")
    return {
      title: copy.restartExpiredTitle,
      body: copy.restartExpiredBody,
    };
  if (props.page.problem === "copy-needs-reconciliation")
    return {
      title: copy.reconnectNeedsReconciliationTitle,
      body: copy.reconnectNeedsReconciliationBody,
    };
  if (props.page.problem === "previous-copy-unconfirmed")
    return {
      title: copy.connectionReview,
      body: copy.previousCopyUnconfirmed,
    };
  if (props.page.problem === "key-replacement-failed")
    return {
      title: copy.keyReplacementFailedTitle,
      body: copy.keyReplacementFailedBody,
    };
  if (props.page.problem === "key-replacement-unconfirmed")
    return {
      title: copy.keyReplacementUnconfirmedTitle,
      body: copy.keyReplacementUnconfirmedBody,
    };
  return null;
});
function dismissIssue() {
  emit("action", {
    type: actionIssue.value ? "dismiss-problem" : "dismiss-confirm",
  });
}
const issue = computed(() => {
  if (actionIssue.value) return actionIssue.value;
  if (props.page.problem === "deletion-unconfirmed")
    return {
      title: copy.deletionUnconfirmedTitle,
      body:
        kind.value === "delete-account"
          ? copy.deleteAccountUnconfirmed.replace(
              "{account}",
              props.page.account ?? "",
            )
          : copy.deleteCopyUnconfirmed.replace(
              "{workspace}",
              props.remote?.name ?? "",
            ),
    };
  if (props.page.problem === "session-expired")
    return { title: copy.sessionExpiredTitle, body: copy.sessionExpired };
  if (props.page.problem === "session-active")
    return {
      title: copy.signOutUnconfirmedTitle,
      body: copy.sessionStillActive,
    };
  if (
    props.page.problem === "session-unconfirmed" ||
    props.page.problem === "caller-changed"
  )
    return {
      title: copy.signOutUnconfirmedTitle,
      body:
        props.page.problem === "caller-changed"
          ? copy.callerChanged
          : copy.sessionUnconfirmed,
    };
  if (props.page.problem === "sign-out-unconfirmed")
    return {
      title: copy.signOutUnconfirmedTitle,
      body: copy.signOutUnconfirmedBody.replace(
        "{account}",
        props.page.account ?? "",
      ),
    };
  return null;
});
const label = computed(() =>
  kind.value && !issue.value ? labels[kind.value] : null,
);
const destructive = computed(
  () => !!session.value || (isDeletion.value && deleteVerified.value),
);
</script>

<template>
  <SituateDialog
    :open="!!label"
    :aria-labelledby="title"
    :aria-describedby="
      label ? (challengeCode ? scope : `${scope} ${effect}`) : undefined
    "
    @cancel.prevent="emit('action', { type: 'dismiss-confirm' })"
  >
    <template #header>
      <h2 :id="title" ref="heading" tabindex="-1">
        {{ challengeCode ? copy.verifyCopyDeletion : label?.[0] }}
      </h2>
    </template>
    <template v-if="kind === 'stop' || kind === 'delete-copy'">
      <p :id="scope">
        <strong>{{ remote?.name }}</strong>
      </p>
      <SyncCodeForm
        v-if="challengeCode && copyDeletion"
        :id="codeForm"
        :key="challengeCode"
        :email="copyDeletion.account"
        :expected-code="challengeCode"
        @verify="emit('action', { type: 'verify-code', code: $event })"
      />
      <div v-else :id="effect">
        <p>
          {{
            kind === "stop"
              ? remote?.ready
                ? copy.stopSyncEffect
                : copy.stopFirstUpload
              : copy.deleteSyncCopyEffect
          }}
        </p>
        <p v-if="kind === 'stop' && status && status !== 'idle'">
          {{ copy.stopSyncPending }}
        </p>
      </div>
    </template>
    <template v-else-if="kind === 'use-local'">
      <p :id="scope">
        <strong>{{ workspaceName }}</strong>
      </p>
      <p :id="effect">{{ copy.keepLocalEffect }}</p>
    </template>
    <template v-else-if="session && page.sessionList">
      <p :id="scope">
        <bdi>{{ session.account }}</bdi
        ><br /><strong>{{
          sessionLabel(page.sessionList, session.target)
        }}</strong>
      </p>
      <div :id="effect">
        <p>{{ copy.endSessionEffect }}</p>
        <p>{{ copy.endSessionLocal }}</p>
      </div>
    </template>
    <template v-else-if="kind === 'sign-out'">
      <p :id="scope">
        <strong>{{ page.account }}</strong>
      </p>
      <p :id="effect">{{ copy.signOutEverywhereEffect }}</p>
    </template>
    <template v-else-if="kind === 'delete-account'">
      <p :id="scope">
        <strong>{{ page.account }}</strong>
      </p>
      <p :id="effect">{{ copy.deleteAccountEffect }}</p>
      <template v-if="accountCopies.length">
        <p>
          <strong>{{ copy.deleteAccountCopies }}</strong>
        </p>
        <ul>
          <li v-for="item in accountCopies" :key="item.id">{{ item.name }}</li>
        </ul>
      </template>
    </template>
    <template #actions>
      <SituateButton
        variant="secondary"
        size="small"
        autofocus
        @click="emit('action', { type: 'dismiss-confirm' })"
        >{{ copy.cancelSyncConfirmation }}</SituateButton
      >
      <SituateButton
        v-if="
          copyDeletion && label && !copyDeletion.verification && canDownloadCopy
        "
        variant="secondary"
        size="small"
        @click="emit('action', { type: 'download-first' })"
        >{{ copy.downloadCopyFirst }}</SituateButton
      >
      <SituateButton
        v-if="challengeCode"
        :form="codeForm"
        type="submit"
        size="small"
      >
        {{ copy.verifyCode }}
      </SituateButton>
      <SituateButton
        v-else-if="label"
        :variant="destructive ? 'danger' : 'primary'"
        size="small"
        @click="emit('action', { type: 'accept-confirm' })"
      >
        {{
          isDeletion && !deleteVerified
            ? copy.continueDeletionVerification
            : label[1]
        }}
      </SituateButton>
    </template>
  </SituateDialog>
  <SituateDialog
    v-if="issue"
    open
    :aria-labelledby="issueId"
    :aria-describedby="issueTextId"
    @cancel.prevent="dismissIssue"
  >
    <template #header
      ><h2 :id="issueId">{{ issue.title }}</h2></template
    >
    <p :id="issueTextId">{{ issue.body }}</p>
    <template #actions>
      <SituateButton size="small" autofocus @click="dismissIssue">
        {{ copy.closeManagement }}
      </SituateButton>
    </template>
  </SituateDialog>
</template>
