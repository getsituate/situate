<script setup lang="ts">
import {
  computed,
  defineAsyncComponent,
  onBeforeUnmount,
  ref,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import { t } from "@situate/localization";
import {
  SituateButton,
  SituateDialog,
  SituateIcon,
  SituateIconButton,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import type { ViewTarget } from "../layout/navigation";
import SyncConflictReview from "./SyncConflictReview.vue";
import SyncSignIn from "./SyncSignIn.vue";
import SyncReconnect from "./SyncReconnect.vue";
import SyncLinkedAccount from "./SyncLinkedAccount.vue";
import SyncLocalOnly from "./SyncLocalOnly.vue";
import type { PreviousConnection } from "./setup";
import { previousConnectionDescription } from "./previous-connection";
import {
  checkMessage,
  exchangeLabel,
  exchangeNeedsAttention,
  isFailedCheck,
  needsResolution,
  problemCode,
  workspaceExchange,
  type ExchangeStatus,
  type FailedCheck,
  type PreservedFiles,
} from "./exchange-status";
import SyncProblemDetails from "./SyncProblemDetails.vue";
import {
  checkUpdates,
  updates,
  updateRequestPending,
} from "../updates/runtime";

const PluginCodeBrowser = defineAsyncComponent(
  () => import("../plugins/PluginCodeBrowser.vue"),
);
const draft = ref<Extract<PreservedFiles, { kind: "pluginDraft" }>>();

const props = defineProps<{
  scope: string;
  workspaceName: string;
  workspaceDisplay?: string;
  exchange: ExchangeStatus;
  linkedEmail?: string;
}>();
const emit = defineEmits<{
  local: [previous: PreviousConnection];
  account: [];
  updates: [];
  navigate: [target: ViewTarget];
}>();
const canCheckUpdates = computed(() =>
  ["current", "check-failed", "download-failed"].includes(updates.phase),
);
function openUpdates() {
  if (canCheckUpdates.value) void checkUpdates();
  emit("updates");
}
const localReason = computed(() => {
  const { phase, reason } = props.exchange;
  if (needsResolution(phase)) return "syncBlocked";
  return phase === "unavailable" ? reason : undefined;
});
const missingOffer = ref(false);
const canRetry = computed(() => {
  const { phase, reason } = props.exchange;
  if (reason) return reason === "accessUnknown";
  return (
    phase !== "applyInterrupted" &&
    (isFailedCheck(phase) ||
      phase === "reconciliationRequired" ||
      phase === "pending")
  );
});
const id = useId();
const heading = useTemplateRef<HTMLElement>("heading");
const dismissedNotice = ref<string>();
const signIn = ref(false);
const confirmStop = ref(false);
const busy = ref(false);
const error = ref<
  "pause" | "continue" | "dismiss" | "accessUnknown" | FailedCheck
>();
const errorMessage = computed(() => {
  switch (error.value) {
    case "dismiss":
      return t("syncExchange.dismissConflictNoticeFailed");
    case "pause":
      return t("syncExchange.stopFailed");
    case "continue":
      return t("syncExchange.actionFailed");
    case "accessUnknown":
      return t("syncConnection.accessUnknown");
    default:
      return error.value ? checkMessage(error.value) : "";
  }
});
let operation = 0;
let check:
  | {
      ticket?: number;
      observedId: number;
      outcome?: Pick<ExchangeStatus, "phase" | "reason">;
      checkingAccess: boolean;
    }
  | undefined;

function finishCheck() {
  if (!check || check.ticket === undefined) return;
  if (check.observedId > check.ticket) {
    check = undefined;
  } else if (check.observedId === check.ticket && check.outcome) {
    const { phase, reason } = check.outcome;
    if (check.checkingAccess && phase === "unavailable") {
      error.value = reason === "accessUnknown" ? "accessUnknown" : "continue";
    } else if (isFailedCheck(phase) && !reason) {
      error.value = phase;
    }
    check = undefined;
  }
}

watch([() => props.scope, () => props.exchange.bindingId], () => {
  draft.value = undefined;
  operation++;
  check = undefined;
  error.value = undefined;
  busy.value = false;
});
watch(
  () => props.exchange,
  ({ checkId, phase, reason }) => {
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
    if (phase !== "checking") check.outcome ??= { phase, reason };
    finishCheck();
  },
);
onBeforeUnmount(() => {
  operation++;
});

async function dismissConflictNotice(event: MouseEvent) {
  const id = props.exchange.conflictNoticeId;
  if (!id) return;
  if (event.currentTarget === document.activeElement)
    heading.value?.focus({ preventScroll: true });
  dismissedNotice.value = id;
  const request = operation;
  try {
    const reply = await workspaceExchange(props.scope, {
      action: "dismissConflictNotice",
      id,
    });
    if (!reply.status || reply.status.conflictNoticeId === id)
      throw new Error();
  } catch {
    if (dismissedNotice.value === id) dismissedNotice.value = undefined;
    if (operation === request && props.exchange.conflictNoticeId === id)
      error.value = "dismiss";
  }
}

async function run(action: "resume" | "syncNow" | "pause", email?: string) {
  if (busy.value) return;
  const request = ++operation;
  const { scope } = props;
  const { bindingId, checkId, reason } = props.exchange;
  const current = () =>
    operation === request &&
    props.scope === scope &&
    props.exchange.bindingId === bindingId;
  check =
    action === "syncNow"
      ? { observedId: checkId ?? 0, checkingAccess: reason === "accessUnknown" }
      : undefined;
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
    <header class="exchange-status">
      <h3 :id="`${id}-status`" ref="heading" tabindex="-1">
        <SituateIcon
          :name="
            exchangeNeedsAttention(exchange)
              ? 'sync-attention'
              : exchange.phase === 'checking'
                ? 'sync-transfer'
                : 'sync-cloud'
          "
        />
        {{
          exchange.phase === "reconciliationRequired" && missingOffer
            ? t("syncExchange.blockedTitle")
            : exchangeLabel(exchange)
        }}
      </h3>
      <slot name="help" />
    </header>
    <SyncLinkedAccount
      v-if="!exchange.reason"
      :email="linkedEmail"
      :exchange="exchange"
    />
    <div
      v-if="
        exchange.preservedFiles?.length &&
        exchange.conflictNoticeId !== dismissedNotice
      "
      class="conflict-notice"
    >
      <div role="status">
        <p>
          {{
            t("syncExchange.versionsKept", {
              count: exchange.preservedFiles.length,
            })
          }}
        </p>
        <ul>
          <li
            v-for="entry in exchange.preservedFiles"
            :key="entry.kind + ':' + entry.copy"
          >
            <SituateButton
              v-if="entry.kind === 'plugin'"
              variant="ghost"
              @click="
                emit('navigate', {
                  kind: 'view',
                  viewId: 'plugins',
                  contentId: entry.copy,
                })
              "
            >
              {{ t("syncExchange.pluginCopy", { name: entry.name }) }}
            </SituateButton>
            <SituateButton
              v-else-if="entry.kind === 'pluginDraft'"
              variant="ghost"
              @click="draft = entry"
            >
              {{ t("syncExchange.pluginDraftCopy", { name: entry.name }) }}
            </SituateButton>
            <SituateButton
              v-else-if="entry.kind === 'conversation'"
              variant="ghost"
              @click="
                emit('navigate', {
                  kind: 'conversation',
                  conversationId: entry.copy,
                })
              "
            >
              {{
                t("syncExchange.chatCopy", {
                  title: entry.title || t("navigation.newChat"),
                })
              }}
            </SituateButton>
            <SituateButton
              v-else
              variant="ghost"
              @click="
                emit('navigate', {
                  kind: 'view',
                  viewId: 'files',
                  contentId: entry.copy,
                })
              "
            >
              {{
                entry.kind === "savedEdit"
                  ? entry.copy
                  : t("syncExchange.preservedPair", {
                      primary: entry.primary,
                      copy: entry.copy,
                    })
              }}
            </SituateButton>
          </li>
        </ul>
      </div>
      <SituateIconButton
        icon="close"
        :label="t('syncExchange.dismissConflictNotice')"
        @click="dismissConflictNotice"
      />
    </div>
    <p v-if="exchange.reason">
      {{ previousConnectionDescription(exchange.reason, workspaceName) }}
    </p>
    <p v-else-if="isFailedCheck(exchange.phase)">
      {{ checkMessage(exchange.phase) }}
    </p>
    <SyncConflictReview
      v-if="exchange.phase === 'reconciliationRequired'"
      :key="exchange.bindingId"
      :scope="scope"
      :binding-id="exchange.bindingId"
      :check-id="exchange.checkId"
      @missing="missingOffer = $event"
    />
    <div class="exchange-actions">
      <SituateButton
        v-if="
          updates.supported &&
          (exchange.phase === 'updateRequired' ||
            exchange.phase === 'pluginManifestUnreadable')
        "
        size="small"
        :disabled="busy || updateRequestPending"
        @click="openUpdates"
      >
        {{ t(canCheckUpdates ? "updates.check" : "updates.title") }}
      </SituateButton>
      <SyncLocalOnly
        :hide-action="!localReason"
        :primary="!!exchange.reason"
        :key="exchange.bindingId"
        :scope="scope"
        :name="workspaceName"
        :folder="workspaceDisplay"
        :binding-id="exchange.bindingId"
        :reason="localReason"
        @local="emit('local', $event)"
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
        v-else-if="canRetry"
        :variant="exchange.reason ? 'secondary' : 'primary'"
        size="small"
        :disabled="busy || exchange.phase === 'checking'"
        @click="run('syncNow')"
      >
        {{
          t(
            exchange.reason
              ? "syncConnection.checkAccess"
              : "syncExchange.checkAgain",
          )
        }}
      </SituateButton>
      <SituateButton
        v-else-if="exchange.reason"
        variant="secondary"
        size="small"
        @click="emit('account')"
      >
        {{ t("syncPilot.account") }}
      </SituateButton>
      <SituateButton
        v-if="!exchange.reason && exchange.phase !== 'paused'"
        variant="ghost"
        size="small"
        :disabled="busy"
        @click="confirmStop = true"
      >
        {{ t("syncExchange.stop") }}
      </SituateButton>
    </div>
    <SyncProblemDetails
      v-if="exchange.problem && !exchange.reason"
      :key="exchange.problem.id"
      :scope="scope"
      :problem="exchange.problem"
      :code="problemCode(exchange.phase)"
    />
  </section>
  <SituateDialog
    v-if="draft"
    open
    :aria-labelledby="`${id}-draft`"
    @cancel.prevent="draft = undefined"
  >
    <template #header>
      <h2 :id="`${id}-draft`">
        {{ t("syncExchange.pluginDraftCopy", { name: draft.name }) }}
      </h2>
    </template>
    <div class="draft-source">
      <PluginCodeBrowser
        :scope="scope"
        :plugin-id="draft.plugin"
        :draft-id="draft.copy"
      />
    </div>
    <template #actions>
      <SituateButton variant="secondary" @click="draft = undefined">{{
        t("documents.close")
      }}</SituateButton>
    </template>
  </SituateDialog>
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

<style scoped>
.draft-source {
  display: flex;
  height: min(52dvh, 32rem);
}
.exchange-status,
.exchange-status h3 {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
}
.conflict-notice {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  justify-self: stretch;
  align-items: start;
  gap: var(--situate-space-2);
  overflow-wrap: anywhere;
}
.conflict-notice p,
.conflict-notice ul {
  margin: 0;
}
.conflict-notice ul {
  padding-inline-start: var(--situate-space-5);
}
.exchange-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2);
}
.exchange-actions:empty {
  display: none;
}
.exchange-status .situate-icon {
  color: var(--situate-muted);
}
</style>
