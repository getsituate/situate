<script setup lang="ts">
import { computed, nextTick, ref, shallowRef, useId, watch } from "vue";
import {
  SituateButton,
  SituateDialog,
  SituateIcon,
  SituateIconButton,
  SituateMenu,
} from "../ui";
import SyncDevices from "./SyncDevices.vue";
import { signedInAccounts } from "./sessions";
import SyncCodeForm from "./SyncCodeForm.vue";
import SyncSetupDialog from "./SyncSetupDialog.vue";
import SyncSignInHelp from "./SyncSignInHelp.vue";
import copy from "../localization/en.synchronization.json";
import type { SyncAction, SyncPage, SyncStore } from "./model";

const props = defineProps<{
  page: SyncPage;
  store: SyncStore;
  active: boolean;
}>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const id = useId();
const add = ref<InstanceType<typeof SituateButton>>();
const buttons = ref<InstanceType<typeof SituateIconButton>[]>([]);
const menu = shallowRef<{
  email: string;
  anchor: HTMLElement;
  initialFocus: "first" | "last";
}>();
const allAccounts = computed(() => props.page.intent === "account");
const accounts = computed(() =>
  signedInAccounts(props.store).filter(
    (address) => allAccounts.value || address === props.page.account,
  ),
);
const reauthenticating = computed(() => props.page.step === "reauthenticate");
const requestingCode = computed(
  () => reauthenticating.value && !props.page.email,
);
const taskOpen = computed(
  () => reauthenticating.value || props.page.step === "delete-account-code",
);
const actionsLabel = (email: string) =>
  copy.accountActions.replace("{email}", email);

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
function act(
  operation: Extract<SyncAction, { type: "account-action" }>["operation"],
) {
  if (menu.value)
    emit("action", {
      type: "account-action",
      email: menu.value.email,
      operation,
    });
  if (operation === "sign-out-here") void nextTick(() => add.value?.focus());
}
function cancelTask() {
  emit("action", { type: "cancel-account-task" });
}

watch(
  () =>
    props.page.step === "account-settings" &&
    !props.page.sessionList &&
    !props.page.confirmation &&
    !props.page.problem,
  async (ready, previous) => {
    if (
      !ready ||
      !props.active ||
      (previous === undefined && !props.page.account)
    )
      return;
    await nextTick();
    const target = buttons.value.find(
      (button) => button.element?.dataset.email === props.page.account,
    );
    // WebKit can ignore focus on a newly inserted row until it has a layout.
    target?.element?.closest("li")?.scrollIntoView({ block: "nearest" });
    (target ?? add.value)?.focus();
  },
  { immediate: true },
);
</script>

<template>
  <section class="sync-account-view" :aria-label="copy.accountTitle">
    <h3 v-if="page.mode === 'manage'">{{ copy.accountTitle }}</h3>
    <p v-if="page.deletedAccount" role="status">
      {{
        copy.accountDeletionConfirmed.replace("{account}", page.deletedAccount)
      }}
    </p>
    <ul v-if="accounts.length" class="sign-ins" role="list">
      <li v-for="address in accounts" :key="address">
        <bdi>{{ address }}</bdi>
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
    <p v-else-if="!allAccounts">{{ copy.accountUnavailable }}</p>
    <SituateButton
      v-if="allAccounts"
      ref="add"
      :variant="accounts.length ? 'ghost' : 'primary'"
      size="small"
      @click="emit('action', { type: 'add-account' })"
    >
      <span v-if="accounts.length" class="add-account">
        <SituateIcon name="plus" />{{ copy.addSignIn }}
      </span>
      <template v-else>{{ copy.signInAction }}</template>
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
        {{ copy.signedInDevices }}
      </SituateButton>
      <SituateButton
        variant="plain"
        tabindex="-1"
        role="menuitem"
        @click="act('reauthenticate')"
      >
        {{ copy.newCodeSignIn }}
      </SituateButton>
      <SituateButton
        variant="plain"
        tabindex="-1"
        role="menuitem"
        @click="act('sign-out-here')"
      >
        {{ copy.signOutHere }}
      </SituateButton>
      <SituateButton
        variant="plain"
        tabindex="-1"
        role="menuitem"
        @click="act('sign-out')"
      >
        {{ copy.signOutEverywhere }}
      </SituateButton>
      <div role="separator" />
      <SituateButton
        variant="plain"
        tabindex="-1"
        role="menuitem"
        @click="act('delete-account')"
      >
        {{ copy.deleteAccount }}
      </SituateButton>
    </SituateMenu>
    <SyncDevices
      v-if="page.sessionList && page.account"
      :page="page"
      @action="emit('action', $event)"
    />
    <SyncSetupDialog
      v-if="
        allAccounts &&
        ['sign-in', 'verify', 'create-account'].includes(page.step)
      "
      :page="page"
      :store="store"
      @action="emit('action', $event)"
    />
    <SituateDialog
      v-if="taskOpen && page.account"
      open
      :aria-labelledby="`${id}-title`"
      @cancel.prevent="cancelTask"
    >
      <template #header>
        <h2 :id="`${id}-title`">
          {{
            reauthenticating ? copy.newCodeSignIn : copy.verifyAccountDeletion
          }}
        </h2>
        <SituateIconButton
          icon="close"
          :label="copy.closeAccountTask"
          @click="cancelTask"
        />
      </template>
      <p v-if="requestingCode">
        <bdi>{{ page.account }}</bdi>
      </p>
      <SyncCodeForm
        v-else
        :id="id"
        focus-on-mount
        :email="page.account"
        @verify="emit('action', { type: 'verify-code', code: $event })"
      />
      <SyncSignInHelp v-if="reauthenticating" />
      <template #actions>
        <SituateButton variant="secondary" size="small" @click="cancelTask">
          {{ copy.cancelSyncConfirmation }}
        </SituateButton>
        <SituateButton
          v-if="requestingCode"
          size="small"
          @click="emit('action', { type: 'request-code', email: page.account })"
        >
          {{ copy.sendCode }}
        </SituateButton>
        <SituateButton v-else :form="id" type="submit" size="small">
          {{ copy.verifyCode }}
        </SituateButton>
      </template>
    </SituateDialog>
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
