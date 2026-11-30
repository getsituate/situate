<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from "vue";
import {
  SituateButton,
  SituateIconButton,
  SituateInput,
  SituateSelect,
} from "../ui";
import type { Workspace } from "../workspaces/api";
import copy from "../localization/en.synchronization.json";
import SyncAccountView from "./SyncAccountView.vue";
import SyncCodeForm from "./SyncCodeForm.vue";
import SyncConfirmation from "./SyncConfirmation.vue";
import SyncConflictView from "./SyncConflictView.vue";
import SyncSetupDialog from "./SyncSetupDialog.vue";
import SyncWorkspaceAccess from "./SyncWorkspaceAccess.vue";
import {
  canDownloadSeparateCopy,
  linkedRemote,
  syncedWorkspaces,
  syncStatusLabel,
  type SyncAction,
  type SyncPage,
  type SyncStore,
} from "./model";

const props = defineProps<{
  page: SyncPage;
  workspace?: Workspace | null;
  known: Workspace[];
  store: SyncStore;
  active?: boolean;
}>();
const emit = defineEmits<{ action: [action: SyncAction] }>();
const accountField = useId();
const emailField = useId();
const codeForm = useId();
const heading = ref<HTMLElement>();
const overviewHeading = ref<HTMLElement>();
const manageAccount = ref<InstanceType<typeof SituateButton>>();
let setupOrigin: HTMLElement | null = null;
const email = ref(props.page.email ?? "");
const workspaces = computed(() =>
  syncedWorkspaces(props.store, props.page.account),
);
const selected = computed(() =>
  workspaces.value.find(({ id }) => id === props.page.remoteId),
);
const local = computed(() =>
  props.known.find(({ id }) => id === props.page.workspaceId),
);
const bound = computed(() => linkedRemote(props.store, props.workspace?.id));
const signedIn = computed(
  () => !!bound.value && props.store.accounts.includes(bound.value.account),
);
const status = computed(
  () => props.store.statuses[props.workspace?.id ?? ""] ?? "idle",
);
const accountDetail = computed(() =>
  [
    "account-settings",
    "change-email",
    "verify-email",
    "delete-account-code",
  ].includes(props.page.step),
);
const signingIn = computed(() =>
  ["sign-in", "verify", "create-account"].includes(props.page.step),
);

function openSetup(
  type: "setup" | "reconnect" | "resume" | "replace",
  event: MouseEvent,
) {
  setupOrigin = event.currentTarget as HTMLElement;
  emit("action", { type });
}

watch(
  () => props.page.step,
  async (step, previous) => {
    if (
      step === "overview" &&
      previous === "account-settings" &&
      props.page.mode !== "settings"
    ) {
      await nextTick();
      manageAccount.value?.focus();
      return;
    }
    if (props.page.mode === "settings") {
      if (step === "overview" && previous !== "overview" && setupOrigin) {
        await nextTick();
        const target = setupOrigin.isConnected
          ? setupOrigin
          : overviewHeading.value;
        target?.focus();
        setupOrigin = null;
      }
      return;
    }
    if (previous === "reconnect-copy" && step === "location") return;
    if (step === "sign-in") email.value = props.page.email ?? "";
    await nextTick();
    heading.value?.focus();
  },
);
</script>

<template>
  <div
    v-if="page.mode === 'settings' && workspace"
    class="settings-group sync-settings"
  >
    <SyncAccountView
      v-if="accountDetail"
      :page="page"
      :store="store"
      :active="active ?? true"
      @action="emit('action', $event)"
    />
    <template v-else-if="page.step === 'conflicts'">
      <SyncConflictView
        v-if="status === 'conflict'"
        @back="emit('action', { type: 'back' })"
        @resolve="emit('action', { type: 'resolve-conflict', version: $event })"
      />
      <p v-else>{{ copy.noConflicts }}</p>
    </template>
    <template v-else>
      <section
        v-if="!bound"
        class="sync-overview"
        aria-label="Synchronization status"
      >
        <h3 ref="overviewHeading" tabindex="-1">{{ copy.localStatus }}</h3>
        <p class="sync-overview-copy">{{ copy.localDescription }}</p>
        <p class="sync-overview-copy">{{ copy.syncBenefit }}</p>
        <SituateButton
          size="small"
          class="sync-overview-action"
          @click="openSetup('setup', $event)"
        >
          Set up synchronization
        </SituateButton>
        <div class="sync-reconnect">
          <p>{{ copy.reconnectQuestion }}</p>
          <SituateButton
            variant="secondary"
            size="small"
            @click="openSetup('reconnect', $event)"
          >
            {{ copy.reconnectCopy }}
          </SituateButton>
        </div>
      </section>
      <section v-else class="sync-overview" aria-label="Synchronization status">
        <h3 ref="overviewHeading" tabindex="-1" aria-live="polite">
          {{ signedIn ? syncStatusLabel(status) : copy.pausedStatus }}
        </h3>
        <p class="sync-overview-copy">
          {{
            signedIn
              ? bound.account
              : copy.accountSignedOut.replace("{account}", bound.account)
          }}
        </p>
        <SituateButton
          v-if="!signedIn"
          size="small"
          class="sync-overview-action"
          @click="openSetup('resume', $event)"
        >
          Sign in again
        </SituateButton>
        <SituateButton
          v-else-if="status === 'conflict'"
          size="small"
          class="sync-overview-action"
          @click="emit('action', { type: 'conflicts' })"
        >
          Review conflicts
        </SituateButton>
      </section>
      <p
        v-if="
          bound &&
          signedIn &&
          status !== 'conflict' &&
          store.resolutions[workspace.id]
        "
        class="settings-section-help"
      >
        Kept
        {{
          store.resolutions[workspace.id] === "local"
            ? "this device’s version"
            : "the other device’s version"
        }}
        of <strong>Weekend plan.md</strong>.
      </p>
      <p v-if="bound && signedIn && !bound.ready" class="settings-section-help">
        The first upload must finish before you can open this workspace on
        another device.
      </p>
      <p v-else-if="bound && signedIn" class="settings-section-help">
        On another device, choose
        <strong>Bring a workspace from sync</strong> and sign in to this
        account.
      </p>
      <template v-if="bound && signedIn">
        <section class="sync-devices">
          <h3>Devices with sync access</h3>
          <div
            v-for="device in bound.devices"
            :key="device"
            class="setting-row sync-setting-row"
          >
            <span>{{ device }}</span>
            <SituateButton
              v-if="device !== 'This device'"
              variant="secondary"
              size="small"
              :aria-label="`Remove access for ${device}`"
              @click="
                emit('action', {
                  type: 'confirm',
                  confirmation: { kind: 'revoke', device },
                })
              "
              >Remove access</SituateButton
            >
          </div>
        </section>
        <div class="sync-actions">
          <SituateButton
            variant="secondary"
            size="small"
            @click="emit('action', { type: 'account-settings' })"
            >Manage account</SituateButton
          >
          <SituateButton
            variant="secondary"
            size="small"
            @click="openSetup('replace', $event)"
            >Replace recovery key</SituateButton
          >
          <SituateButton
            variant="secondary"
            size="small"
            @click="
              emit('action', {
                type: 'confirm',
                confirmation: { kind: 'stop' },
              })
            "
            >Stop syncing on this device</SituateButton
          >
          <SituateButton
            variant="secondary"
            size="small"
            @click="
              emit('action', {
                type: 'confirm',
                confirmation: { kind: 'delete-copy' },
              })
            "
            >Delete synced copy</SituateButton
          >
        </div>
      </template>
      <SyncSetupDialog
        :workspace="workspace"
        :store="store"
        :page="page"
        @action="emit('action', $event)"
      />
    </template>
    <SyncConfirmation
      :page="page"
      :store="store"
      :remote="bound"
      :status="status"
      @action="emit('action', $event)"
    />
  </div>

  <div
    v-else-if="page.mode !== 'settings'"
    class="settings-group sync-settings"
  >
    <SyncAccountView
      v-if="accountDetail"
      :page="page"
      :store="store"
      active
      @action="emit('action', $event)"
    />
    <template v-else-if="signingIn">
      <div class="sync-step-heading">
        <SituateIconButton
          v-if="page.step !== 'sign-in' || store.accounts.length"
          icon="back"
          label="Back"
          @click="emit('action', { type: 'back' })"
        />
        <h3 ref="heading" tabindex="-1">
          {{
            page.step === "verify"
              ? "Check your email"
              : page.step === "create-account"
                ? "Create a Situate account"
                : "Sign in to Situate"
          }}
        </h3>
      </div>
      <form
        v-if="page.step === 'sign-in'"
        class="sync-sign-in"
        @submit.prevent="emit('action', { type: 'request-code', email })"
      >
        <label :for="emailField">Email address</label>
        <SituateInput
          :id="emailField"
          v-model="email"
          type="email"
          required
          autocomplete="off"
        />
        <SituateButton type="submit" size="small">Send code</SituateButton>
      </form>
      <div v-else-if="page.step === 'verify'" class="sync-sign-in">
        <SyncCodeForm
          :id="codeForm"
          :email="page.email"
          @verify="emit('action', { type: 'verify-code', code: $event })"
        />
        <SituateButton :form="codeForm" type="submit" size="small"
          >Verify code</SituateButton
        >
      </div>
      <template v-else>
        <p>Create an account for {{ page.email }}?</p>
        <SituateButton
          size="small"
          @click="emit('action', { type: 'create-account' })"
          >Create account</SituateButton
        >
      </template>
    </template>
    <template v-else-if="selected && page.step !== 'overview'">
      <div class="sync-step-heading">
        <SituateIconButton
          v-if="page.mode !== 'bring'"
          icon="back"
          label="Back"
          @click="emit('action', { type: 'back' })"
        />
        <h3 ref="heading" tabindex="-1">{{ selected.name }}</h3>
      </div>
      <SyncWorkspaceAccess
        v-if="page.mode === 'bring'"
        :page="page"
        :remote="selected"
        :local="local"
        :allow-separate-copy="canDownloadSeparateCopy(store, selected)"
        :next-key="store.nextKey"
        @action="emit('action', $event)"
      />
      <section v-else class="sync-devices">
        <h3>Devices with sync access</h3>
        <div
          v-for="device in selected.devices"
          :key="device"
          class="setting-row sync-setting-row"
        >
          <span>{{ device }}</span>
          <SituateButton
            v-if="device !== 'This device'"
            variant="secondary"
            size="small"
            :aria-label="`Remove access for ${device}`"
            @click="
              emit('action', {
                type: 'confirm',
                confirmation: { kind: 'revoke', device },
              })
            "
            >Remove access</SituateButton
          >
        </div>
        <p v-if="!selected.devices.length">No devices have access.</p>
        <div class="sync-actions">
          <SituateButton
            v-if="!local"
            variant="secondary"
            size="small"
            @click="emit('action', { type: 'download-first' })"
            >Download a copy</SituateButton
          >
          <SituateButton
            variant="secondary"
            size="small"
            @click="
              emit('action', {
                type: 'confirm',
                confirmation: { kind: 'delete-copy' },
              })
            "
            >Delete synced copy</SituateButton
          >
        </div>
      </section>
    </template>
    <template v-else>
      <div v-if="store.accounts.length" class="setting-row sync-setting-row">
        <label :for="accountField">Situate account</label>
        <SituateSelect
          :id="accountField"
          :value="page.account ?? ''"
          @change="
            emit('action', {
              type: 'choose-account',
              email: ($event.target as HTMLSelectElement).value,
            })
          "
        >
          <option value="" disabled>Choose an account</option>
          <option
            v-for="address in store.accounts"
            :key="address"
            :value="address"
          >
            {{ address }}
          </option>
        </SituateSelect>
      </div>
      <div class="sync-actions">
        <SituateButton
          variant="secondary"
          size="small"
          @click="emit('action', { type: 'add-account' })"
          >{{
            store.accounts.length ? "Add another account" : "Sign in"
          }}</SituateButton
        >
        <SituateButton
          v-if="page.mode === 'manage' && page.account"
          ref="manageAccount"
          variant="ghost"
          size="small"
          @click="emit('action', { type: 'account-settings' })"
          >Manage account</SituateButton
        >
      </div>
      <section v-if="page.account" class="settings-group">
        <h3>Synced workspaces</h3>
        <div
          v-for="item in workspaces"
          :key="item.id"
          class="setting-row sync-setting-row"
        >
          <strong>{{ item.name }}</strong>
          <SituateButton
            variant="secondary"
            size="small"
            :aria-label="
              page.mode === 'bring'
                ? `Open ${item.name}`
                : `View devices for ${item.name}`
            "
            @click="emit('action', { type: 'choose-workspace', id: item.id })"
            >{{
              page.mode === "bring" ? "Open" : "View devices"
            }}</SituateButton
          >
        </div>
        <p v-if="!workspaces.length" class="settings-section-help">
          No synced workspaces for this account.
        </p>
      </section>
    </template>
    <SyncConfirmation
      :page="page"
      :store="store"
      :remote="selected"
      @action="emit('action', $event)"
    />
  </div>
</template>

<style scoped>
.sync-settings {
  container-type: inline-size;
}
.sync-overview {
  overflow-wrap: anywhere;
}
.sync-overview h3:focus {
  outline: none;
}
.sync-overview-copy {
  max-inline-size: 54ch;
  margin-block: var(--situate-space-2) 0;
  line-height: 1.55;
}
.sync-overview-copy + .sync-overview-copy {
  margin-block-start: var(--situate-space-3);
}
.sync-overview-action {
  margin-block-start: var(--situate-space-4);
}
.sync-reconnect {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-2);
  margin-block-start: var(--situate-space-6);
  font-size: var(--situate-text-small);
}
.sync-reconnect p {
  margin: 0;
  color: var(--situate-muted);
}
.sync-reconnect button:hover {
  background: var(--situate-paper);
  color: var(--situate-ink);
}
.sync-setting-row p {
  max-width: none;
  overflow-wrap: anywhere;
}
.sync-step-heading,
.sync-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--situate-space-3);
}
.sync-step-heading > button {
  flex-shrink: 0;
}
.sync-actions {
  margin-block: var(--situate-space-4) var(--situate-space-6);
}
.sync-sign-in {
  display: grid;
  justify-items: start;
  gap: var(--situate-space-3);
  width: min(100%, 24rem);
  margin-block-start: var(--situate-space-4);
}
.sync-sign-in > :is(form, .situate-input) {
  inline-size: 100%;
}
.sync-sign-in label {
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
}
.sync-devices {
  margin-block-start: var(--situate-space-6);
}
@container (max-width: 475px) {
  .sync-setting-row {
    flex-wrap: wrap;
    gap: var(--situate-space-3);
  }
  .sync-setting-row > .situate-select {
    width: 100%;
    max-width: 100%;
  }
}
</style>
