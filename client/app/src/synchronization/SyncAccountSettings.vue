<script setup lang="ts">
import {
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  shallowRef,
  useId,
} from "vue";
import { localizeError, t, type MessageKey } from "@situate/localization";
import {
  SituateButton,
  SituateDialog,
  SituateIcon,
  SituateIconButton,
  SituateMenu,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncAccountDeletion from "./SyncAccountDeletion.vue";
import SyncSessions from "./SyncSessions.vue";
import SyncSignIn from "./SyncSignIn.vue";
import { savedSignIns, syncAccount } from "./pilot";
import type { RestoreAccount } from "./restore";

const props = defineProps<{
  scope?: string;
  focusLinked?: boolean;
  initialEmail?: string;
  canDownload?: boolean;
}>();
const emit = defineEmits<{ download: [account: RestoreAccount] }>();
const id = useId();
const add = ref<InstanceType<typeof SituateButton>>();
const buttons = ref<InstanceType<typeof SituateIconButton>[]>([]);
const menu = shallowRef<{
  email: string;
  anchor: HTMLElement;
  initialFocus: "first" | "last";
}>();
const accounts = ref<string[]>([]);
const loading = ref(true);
const error = ref<MessageKey>();
const failed = ref(false);
const busy = ref(false);
const deleted = ref("");
type Action = "sessions" | "reauthenticate" | "sign-out" | "delete-account";
const task = ref<
  { kind: Action; email: string } | { kind: "signIn"; email?: never }
>();
const actionsLabel = (email: string) =>
  t("syncConnection.accountActions", { email });
let active = true;
onBeforeUnmount(() => (active = false));

function openMenu(email: string, event: MouseEvent | KeyboardEvent) {
  const anchor = event.currentTarget as HTMLElement;
  anchor.focus();
  menu.value = {
    email,
    anchor,
    initialFocus:
      event instanceof KeyboardEvent && event.key === "ArrowUp"
        ? "last"
        : "first",
  };
}

function act(kind: Action) {
  if (menu.value) task.value = { kind, email: menu.value.email };
}

async function focus(email?: string) {
  await nextTick();
  const target = buttons.value.find(
    (button) => button.element?.dataset.email === email,
  );
  // WebKit can ignore focus on a newly inserted row until it has a layout.
  target?.element?.closest("li")?.scrollIntoView({ block: "nearest" });
  (target ?? add.value)?.focus();
}

async function refresh(target?: string, initial = false) {
  loading.value = true;
  try {
    const emails = await savedSignIns();
    if (!active) return;
    accounts.value = emails;
    failed.value = false;
    if (initial && props.focusLinked && props.scope) {
      const linked = await savedSignIns(props.scope).catch(() => []);
      if (linked.length === 1 && emails.includes(linked[0]!))
        target = linked[0];
    }
  } catch {
    if (!active) return;
    failed.value = true;
    error.value = "syncPilot.couldNotCheckAccounts";
  } finally {
    if (active) loading.value = false;
  }
  if (active && !failed.value && (!initial || target)) await focus(target);
}
onMounted(() => refresh(props.initialEmail, true));

function finish(address?: string) {
  const email = address ?? task.value?.email;
  task.value = undefined;
  deleted.value = "";
  void refresh(email);
}

function deletedAccount() {
  const email = task.value?.email;
  finish();
  deleted.value = email ?? "";
}

async function signOutHere(email: string) {
  if (busy.value) return;
  busy.value = true;
  menu.value = undefined;
  try {
    const reply = await syncAccount({ action: "signOut", email });
    if (reply.kind !== "signedOut") throw new Error();
    if (active) finish();
  } catch (cause) {
    if (!active) return;
    if ((cause as { reason?: unknown } | null)?.reason === "sessionExpired")
      finish();
    else error.value = "syncPilot.localSignOutUnconfirmed";
  } finally {
    busy.value = false;
  }
}

async function signOutEverywhere(email: string) {
  if (busy.value) return;
  busy.value = true;
  try {
    const reply = await syncAccount({ action: "signOutAll", email });
    if (!active) return;
    if (reply.kind !== "signedOutAll") throw new Error();
    if (reply.credentialCleanupPending)
      error.value = "syncPilot.signedOutCleanupPending";
  } catch (cause) {
    if (!active) return;
    const failure = cause as {
      reason?: unknown;
      credentialCleanupPending?: unknown;
    } | null;
    if (failure?.reason !== "sessionExpired") {
      error.value = "syncPilot.signOutUnconfirmed";
      return;
    }
    error.value =
      failure.credentialCleanupPending === true
        ? "syncPilot.expiredCleanupPending"
        : "syncPilot.signInAgain";
  } finally {
    busy.value = false;
  }
  task.value = undefined;
  if (!error.value) finish();
}
function dismissError() {
  error.value = undefined;
  if (!failed.value && !task.value) finish();
}
</script>

<template>
  <section class="sync-account-view" :aria-label="t('syncPilot.account')">
    <p v-if="loading || (busy && !task)" role="status">
      {{ t("workspace.working") }}
    </p>
    <SituateButton v-else-if="failed" size="small" @click="refresh()">{{
      t("syncExchange.checkAgain")
    }}</SituateButton>
    <template v-else>
      <p v-if="deleted" role="status">
        {{ t("syncDeletion.confirmed", { email: deleted }) }}
      </p>
      <ul v-if="accounts.length" class="sign-ins" role="list">
        <li v-for="address in accounts" :key="address">
          <bdi data-localization-content="user">{{ address }}</bdi>
          <SituateIconButton
            ref="buttons"
            icon="more"
            :data-email="address"
            :label="actionsLabel(address)"
            :show-tooltip="menu?.email !== address"
            aria-haspopup="menu"
            :aria-expanded="menu?.email === address"
            @click="openMenu(address, $event)"
            @keydown.down.prevent="openMenu(address, $event)"
            @keydown.up.prevent="openMenu(address, $event)"
          />
        </li>
      </ul>

      <SituateButton
        ref="add"
        :variant="accounts.length ? 'ghost' : 'primary'"
        size="small"
        @click="task = { kind: 'signIn' }"
      >
        <span v-if="accounts.length" class="add-account">
          <SituateIcon name="plus" />{{ t("syncConnection.addAccount") }}
        </span>
        <template v-else>{{ t("syncPilot.signInAction") }}</template>
      </SituateButton>
      <SituateMenu
        v-if="menu"
        open
        :anchor="menu.anchor"
        :initial-focus="menu.initialFocus"
        :label="actionsLabel(menu.email)"
        @close="menu = undefined"
      >
        <SituateButton
          variant="plain"
          tabindex="-1"
          role="menuitem"
          @click="act('sessions')"
        >
          {{ t("syncSessions.title") }}
        </SituateButton>
        <SituateButton
          variant="plain"
          tabindex="-1"
          role="menuitem"
          @click="act('reauthenticate')"
        >
          {{ t("syncPilot.signInWithNewCode") }}
        </SituateButton>
        <SituateButton
          variant="plain"
          tabindex="-1"
          role="menuitem"
          @click="signOutHere(menu.email)"
        >
          {{ t("syncPilot.signOutHere") }}
        </SituateButton>
        <SituateButton
          variant="plain"
          tabindex="-1"
          role="menuitem"
          @click="act('sign-out')"
        >
          {{ t("syncPilot.signOut") }}
        </SituateButton>
        <div role="separator" />
        <SituateButton
          variant="plain"
          tabindex="-1"
          role="menuitem"
          @click="act('delete-account')"
        >
          {{ t("syncDeletion.action") }}
        </SituateButton>
      </SituateMenu>
    </template>
    <SyncSignIn
      v-if="task?.kind === 'signIn' || task?.kind === 'reauthenticate'"
      :reauthenticate="task.email"
      @close="finish()"
      @continue="finish"
    />
    <SyncSessions
      v-else-if="task?.kind === 'sessions'"
      :email="task.email"
      @close="finish()"
    />
    <SyncAccountDeletion
      v-else-if="task?.kind === 'delete-account'"
      :email="task.email"
      :scope="scope"
      :can-download="!!canDownload"
      @close="finish()"
      @deleted="deletedAccount"
      @download="emit('download', $event)"
    />
    <SituateDialog
      v-else-if="task?.kind === 'sign-out'"
      open
      :aria-labelledby="`${id}-title`"
      @cancel.prevent="!busy && finish()"
    >
      <template #header
        ><h2 :id="`${id}-title`">{{ t("syncPilot.signOut") }}</h2></template
      >
      <p>{{ t("syncPilot.signOutHelp", { email: task.email }) }}</p>
      <p v-if="busy" role="status">{{ t("workspace.working") }}</p>
      <template #actions>
        <SituateButton
          variant="secondary"
          size="small"
          autofocus
          :disabled="busy"
          @click="finish()"
          >{{ t("navigation.cancel") }}</SituateButton
        >
        <SituateButton
          size="small"
          :disabled="busy"
          @click="signOutEverywhere(task.email)"
          >{{ t("syncPilot.signOut") }}</SituateButton
        >
      </template>
    </SituateDialog>
    <ErrorDialog
      :open="!!error"
      :message="error ? localizeError(error) : ''"
      @dismiss="dismissError"
    />
  </section>
</template>

<style scoped>
.sync-account-view {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  justify-items: start;
  gap: var(--situate-space-3);
  overflow-wrap: anywhere;
}
.sync-account-view > :is(h3, p) {
  margin: 0;
}
.sign-ins {
  margin: 0;
  padding: 0;
  list-style: none;
  inline-size: 100%;
}
.sign-ins li {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-3);
  padding-block: var(--situate-space-2);
  border-block-end: 1px solid var(--situate-line);
  font-weight: var(--situate-weight-emphasis);
}
.add-account {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
}
</style>
