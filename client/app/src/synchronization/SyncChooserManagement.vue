<script setup lang="ts">
import {
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  useId,
  useTemplateRef,
} from "vue";
import { localizeError, t, type MessageKey } from "@situate/localization";
import { SituateButton } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncIdentity from "./SyncIdentity.vue";
import SyncManagementSettings from "./SyncManagementSettings.vue";
import SyncSignIn from "./SyncSignIn.vue";
import {
  chooserManagement,
  type ChooserDeletion,
  type ChooserOwner,
} from "./chooserManagement";
import type { RestoreCopy } from "./restore";
import { workspaceLabel, type DisplayNames } from "./display-names";

const emit = defineEmits<{
  close: [];
  account: [email: string];
  download: [copy: RestoreCopy];
}>();
const id = useId();
const heading = useTemplateRef<HTMLElement>("heading");
const email = ref("");
const owner = ref<ChooserOwner>();
const copies = ref<string[]>([]);
const names = ref<DisplayNames>();
const copyName = (copy: string) => workspaceLabel(copy, names.value);
const next = ref<string | null>(null);
const listed = ref(false);
const selection = ref<string>();
const recovery = ref<ChooserDeletion>();
const signingIn = ref(true);
const lookupOnly = ref(true);
const busy = ref(false);
const error = ref<MessageKey>();
let active = true;
let selectedButton: HTMLElement | null = null;

onMounted(() => heading.value?.focus());
onBeforeUnmount(() => {
  active = false;
});

async function run(task: () => Promise<void>, fallback: MessageKey) {
  if (busy.value) return;
  busy.value = true;
  try {
    await task();
  } catch (cause) {
    if (!active) return;
    error.value =
      cause === "sessionExpired" ? "syncManagement.signInAgain" : fallback;
  } finally {
    if (active) busy.value = false;
  }
}

async function list(after?: string) {
  const reply = await chooserManagement({
    action: "catalog",
    email: email.value,
    after,
    owner: owner.value,
  });
  if (!active) return;
  if (reply.kind !== "catalog") throw new Error();
  owner.value = reply.owner;
  names.value = {
    workspaceNames: {
      ...(after ? names.value?.workspaceNames : undefined),
      ...reply.workspaceNames,
    },
  };
  copies.value = after
    ? [...new Set([...copies.value, ...reply.copies])]
    : reply.copies;
  next.value = reply.next;
  listed.value = true;
}

async function checkDeletion() {
  const account = owner.value;
  if (!account) return;
  const reply = await chooserManagement({
    action: "checkDeletion",
    email: email.value,
    owner: account,
  });
  if (!active) return;
  if (reply.kind === "noPendingDeletion") {
    recovery.value = undefined;
    return;
  }
  if (
    reply.kind !== "deletion" ||
    reply.outcome.operation.intent.kind !== "delete"
  )
    throw new Error();
  recovery.value = reply;
  if (reply.outcome.kind === "resolved") {
    if (reply.outcome.outcome.kind === "committed") removeCopy(reply.copyId);
    else
      error.value =
        reply.outcome.outcome.reason === "unusableProof"
          ? "syncManagement.codeExpired"
          : "syncManagement.changeRejected";
  }
}

function cancelSignIn() {
  signingIn.value = false;
  lookupOnly.value = false;
}

async function signIn(address: string) {
  cancelSignIn();
  email.value = address;
  owner.value = undefined;
  copies.value = [];
  next.value = null;
  recovery.value = undefined;
  listed.value = false;
  await run(async () => {
    await list();
    if (active) await checkDeletion();
  }, "syncChooser.checkFailed");
  if (active && !error.value) heading.value?.focus();
}

function select(copyId: string, event: MouseEvent) {
  if (busy.value || !owner.value || !copies.value.includes(copyId)) return;
  selectedButton = event.currentTarget as HTMLElement;
  selection.value = copyId;
  void nextTick(() => heading.value?.focus());
}

function removeCopy(copyId: string) {
  copies.value = copies.value.filter((copy) => copy !== copyId);
}

async function backToCopies() {
  selection.value = undefined;
  await nextTick();
  if (selectedButton?.isConnected) selectedButton.focus();
  else heading.value?.focus();
  await run(checkDeletion, "syncManagement.checkFailed");
}

async function acknowledge() {
  const account = owner.value;
  const current = recovery.value;
  if (!account || current?.outcome.kind !== "resolved") return;
  await run(async () => {
    const reply = await chooserManagement({
      action: "acknowledgeDeletion",
      email: email.value,
      owner: account,
      operationId: current.outcome.operation.id,
    });
    if (reply.kind !== "acknowledged") throw new Error();
    if (active) recovery.value = undefined;
  }, "syncManagement.checkFailed");
}
</script>

<template>
  <section class="sync-chooser" :aria-labelledby="`${id}-title`">
    <header class="sync-chooser-actions">
      <h2 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{ t("syncSetup.title") }}
      </h2>
      <SituateButton
        v-if="selection"
        variant="secondary"
        size="small"
        @click="backToCopies"
      >
        {{ t("syncChooser.backToCopies") }}
      </SituateButton>
      <SituateButton
        v-else
        variant="secondary"
        size="small"
        @click="emit('close')"
        >{{ t("workspace.close") }}</SituateButton
      >
    </header>
    <SyncManagementSettings
      v-if="owner && selection"
      :key="selection"
      :chooser="{ owner, copyId: selection, email }"
      :workspace-name="copyName(selection)"
      @deleted="removeCopy(selection)"
      @download="emit('download', $event)"
    />
    <template v-else>
      <div v-if="owner" class="sync-chooser-actions">
        <p>{{ t("syncManagement.account", { email }) }}</p>
        <SituateButton
          variant="ghost"
          size="small"
          :disabled="busy"
          @click="signingIn = true"
        >
          {{ t("syncManagement.chooseSignIn") }}
        </SituateButton>
        <SituateButton
          variant="ghost"
          size="small"
          :disabled="busy"
          @click="emit('account', email)"
          >{{ t("syncConnection.manageAccount") }}</SituateButton
        >
      </div>
      <SituateButton
        v-else
        size="small"
        :disabled="busy"
        @click="signingIn = true"
        >{{ t("syncPilot.signIn") }}</SituateButton
      >
      <p v-if="busy" role="status">{{ t("workspace.working") }}</p>
      <section
        v-if="recovery"
        class="settings-group"
        :aria-labelledby="`${id}-deletion`"
      >
        <h3 :id="`${id}-deletion`">{{ t("syncChooser.deletionTitle") }}</h3>
        <SyncIdentity kind="workspace" :name="copyName(recovery.copyId)" />
        <p v-if="recovery.outcome.kind === 'pending'" role="status">
          {{ t("syncManagement.pendingDeletion") }}
        </p>
        <p
          v-else-if="recovery.outcome.outcome.kind === 'committed'"
          role="status"
        >
          {{ t("syncManagement.deleted") }}
        </p>
        <SituateButton
          v-if="recovery.outcome.kind === 'resolved'"
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="acknowledge"
          >{{ t("syncManagement.acknowledge") }}</SituateButton
        >
        <SituateButton
          v-else
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="run(checkDeletion, 'syncManagement.checkFailed')"
          >{{ t("syncManagement.checkOutcome") }}</SituateButton
        >
      </section>
      <section
        v-if="listed"
        class="settings-group"
        :aria-labelledby="`${id}-copies`"
      >
        <h3 :id="`${id}-copies`">{{ t("syncRestore.syncedWorkspaces") }}</h3>
        <p v-if="copies.length">{{ t("syncRestore.identifyCopy") }}</p>
        <ul v-if="copies.length" class="sync-chooser-copies">
          <li v-for="copy in copies" :key="copy">
            <SyncIdentity kind="workspace" :name="copyName(copy)" />
            <SituateButton
              variant="secondary"
              size="small"
              :aria-label="
                t('syncChooser.manageWorkspace', {
                  name: copyName(copy),
                })
              "
              :disabled="busy"
              @click="select(copy, $event)"
              >{{ t("syncChooser.manage") }}</SituateButton
            >
          </li>
        </ul>
        <p v-else-if="!next">{{ t("syncChooser.noCopies") }}</p>
        <SituateButton
          v-if="next"
          variant="ghost"
          size="small"
          :disabled="busy"
          @click="run(() => list(next ?? undefined), 'syncChooser.checkFailed')"
          >{{ t("syncChooser.moreCopies") }}</SituateButton
        >
      </section>
    </template>
  </section>
  <SyncSignIn
    v-if="signingIn"
    setup
    :lookup-only="lookupOnly"
    :choose="!!owner"
    @close="cancelSignIn"
    @continue="signIn"
  />
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="error = undefined"
  />
</template>

<style scoped>
.sync-chooser {
  display: grid;
  align-content: start;
  justify-items: start;
  gap: var(--situate-space-4);
  padding: var(--situate-space-5);
  min-inline-size: 0;
  overflow: auto;
}
.sync-chooser :is(h2, h3, p) {
  margin: 0;
  overflow-wrap: anywhere;
}
.sync-chooser-actions,
.sync-chooser-copies li {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--situate-space-2) var(--situate-space-3);
}
.sync-chooser-copies {
  list-style: none;
  padding: 0;
  margin: 0;
}
.sync-chooser-copies li {
  justify-content: space-between;
  padding-block: var(--situate-space-2);
}
.sync-chooser-copies li + li {
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
</style>
