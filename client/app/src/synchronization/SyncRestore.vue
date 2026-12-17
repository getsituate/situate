<script setup lang="ts">
import { computed, nextTick, onMounted, ref, useId, useTemplateRef } from "vue";
import { localizeError, t } from "@situate/localization";
import {
  SituateButton,
  SituateDisclosure,
  SituateField,
  SituateIconButton,
  SituateInput,
  SituateProgress,
} from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import { chooseParent, nameError, type Workspace } from "../workspaces/api";
import SyncIdentity from "./SyncIdentity.vue";
import SyncPairingChooser from "./SyncPairingChooser.vue";
import SyncSignIn from "./SyncSignIn.vue";
import { workspaceLabel } from "./display-names";
import {
  catalogForCopy,
  syncRestore,
  type Catalog,
  type CopySelection,
  type RestoreAccount,
  type RestoreCopy,
} from "./restore";

type Step =
  | "catalog"
  | "checkingAccess"
  | "approvalPending"
  | "access"
  | "key"
  | "existing"
  | "destination"
  | "paused";
const props = defineProps<{ initialAccount?: RestoreAccount | RestoreCopy }>();
const emit = defineEmits<{ close: []; opened: [] }>();
const id = useId();
const heading = useTemplateRef<HTMLElement>("heading");
const keyField = useTemplateRef<InstanceType<typeof SituateInput>>("keyField");
const folderButton =
  useTemplateRef<InstanceType<typeof SituateButton>>("folderButton");
const resumeButton =
  useTemplateRef<InstanceType<typeof SituateButton>>("resumeButton");
const checkAccessButton =
  useTemplateRef<InstanceType<typeof SituateButton>>("checkAccessButton");
const signIn = ref(!props.initialAccount);
let initialAccount = props.initialAccount;
const initialCopy =
  initialAccount && "copy" in initialAccount ? initialAccount : undefined;
const step = ref<Step>(initialCopy ? "checkingAccess" : "catalog");
const busy = ref(false);
const downloading = ref(false);
const canRetire = ref(false);
const error = ref("");
const invalidKey = ref(false);
const key = ref("");
const name = ref("");
const invalidName = ref(false);
const parent = ref<Workspace | null>(null);
const email = ref(initialCopy?.email ?? "");
const catalog = ref<Catalog | null>(null);
const selected = ref<CopySelection | null>(null);
const existing = ref<{ binding: string; folder: string }>();
const approvingDevices = computed(
  () =>
    selected.value && catalog.value?.approvingDevices?.[selected.value.copy],
);
let selectionTrigger: HTMLElement | null = null;
onMounted(() => {
  if (initialCopy) {
    const { account, device, copy } = initialCopy;
    void openCopy({ account, device, copy });
  } else if (initialAccount) void loadCatalog(initialAccount.email);
});

function copyName(copy: string) {
  return initialCopy?.copy === copy && initialCopy.name
    ? initialCopy.name
    : workspaceLabel(copy, catalog.value ?? undefined);
}
const path = computed(() =>
  parent.value && name.value && !nameError(name.value)
    ? `${parent.value.display.replace(/\/$/u, "")}/${name.value}`
    : "",
);

async function show(next: Step, focus = true) {
  step.value = next;
  key.value = "";
  invalidKey.value = false;
  await nextTick();
  if (!focus) return;
  if (next === "key") keyField.value?.focus();
  else heading.value?.focus();
}

function report(cause: unknown) {
  error.value = typeof cause === "string" ? cause : "syncRestore.failed";
}

async function loadCatalog(address: string, more = false) {
  if (busy.value) return;
  const previous = more ? catalog.value : null;
  if (!more) catalog.value = null;
  email.value = address;
  signIn.value = false;
  busy.value = true;
  try {
    await show("catalog");
    const reply = await syncRestore({
      action: "catalog",
      email: address,
      ...(previous?.next
        ? {
            after: previous.next,
            account: previous.account,
            device: previous.device,
          }
        : initialAccount
          ? { account: initialAccount.account, device: initialAccount.device }
          : {}),
    });
    if (reply.kind !== "catalog") throw new Error();
    initialAccount = undefined;
    catalog.value = {
      ...reply,
      copies: [...(previous?.copies ?? []), ...reply.copies],
      workspaceNames: { ...previous?.workspaceNames, ...reply.workspaceNames },
      deviceNames: { ...previous?.deviceNames, ...reply.deviceNames },
      approvingDevices: {
        ...previous?.approvingDevices,
        ...reply.approvingDevices,
      },
    };
  } catch (cause) {
    report(cause);
  } finally {
    busy.value = false;
  }
}

async function selectCopy(copy: string, event: MouseEvent) {
  if (busy.value || !catalog.value) return;
  selectionTrigger = event.currentTarget as HTMLElement;
  const { account, device } = catalog.value;
  await openCopy({ account, device, copy });
}

async function openCopy(selection: CopySelection) {
  selected.value = selection;
  existing.value = undefined;
  parent.value = null;
  const suggested = copyName(selection.copy);
  name.value = nameError(suggested) ? "" : suggested;
  invalidName.value = false;
  await access(false);
}

async function chooseFolder(pick: boolean) {
  if (busy.value) return;
  busy.value = true;
  try {
    const chosen = await chooseParent(pick);
    if (chosen) parent.value = chosen;
  } catch (cause) {
    report(cause);
  } finally {
    busy.value = false;
    await nextTick();
    if (pick && !error.value) folderButton.value?.focus();
  }
}

async function access(useKey: boolean) {
  if (busy.value || !selected.value) return;
  busy.value = true;
  invalidKey.value = false;
  try {
    if (!useKey && step.value !== "approvalPending")
      await show("checkingAccess");
    const args = { email: email.value, selected: selected.value };
    const request = syncRestore(
      useKey
        ? { action: "unlock", key: key.value, ...args }
        : { action: "access", ...args },
    );
    key.value = "";
    const reply = await request;
    if (reply.kind === "approvalPending") await show("approvalPending");
    else if (reply.kind === "existing" && !useKey) {
      existing.value = reply;
      await show("existing");
    } else if (reply.kind === "access" && (!useKey || reply.unlocked)) {
      if (!reply.unlocked && initialCopy && !catalog.value)
        catalog.value = await catalogForCopy(email.value, selected.value);
      await show(reply.unlocked ? "destination" : "access");
    } else throw new Error();
  } catch (cause) {
    if (useKey && cause === "syncRestore.keyRejected") invalidKey.value = true;
    else {
      if (
        cause === "syncRestore.approvalCheckFailed" ||
        cause === "syncRestore.approvalCheckDenied"
      ) {
        await show("approvalPending", false);
      } else if (cause === "syncRestore.approvalRejected") {
        await show("checkingAccess", false);
      }
      report(cause);
    }
  } finally {
    busy.value = false;
  }
  if (step.value === "destination" && !parent.value) await chooseFolder(false);
  if (invalidKey.value) keyField.value?.focus();
}

async function openExisting() {
  if (busy.value || !selected.value || !existing.value) return;
  busy.value = true;
  try {
    const reply = await syncRestore({
      action: "openExisting",
      email: email.value,
      selected: selected.value,
      binding: existing.value.binding,
    });
    if (reply.kind !== "opened") throw new Error();
    emit("opened");
  } catch (cause) {
    report(cause);
  } finally {
    busy.value = false;
  }
}

async function admitted() {
  await show("destination");
  if (!parent.value) await chooseFolder(false);
}

async function download() {
  if (busy.value || !selected.value || !parent.value) return;
  invalidName.value = !!nameError(name.value);
  if (!path.value) return;
  busy.value = downloading.value = true;
  try {
    const reply = await syncRestore({
      action: "download",
      email: email.value,
      selected: selected.value,
      parent: parent.value.id,
      name: name.value,
      destination: path.value,
      ...(existing.value && { separateFrom: existing.value.binding }),
    });
    if (reply.kind !== "opened") throw new Error();
    emit("opened");
  } catch (cause) {
    canRetire.value =
      cause === "syncRestore.destinationPending" ||
      cause === "syncRestore.previousDestination";
    if (cause === "syncRestore.interrupted" || canRetire.value) {
      await show("paused", false);
    }
    report(cause);
  } finally {
    downloading.value = busy.value = false;
  }
}

async function retire() {
  if (busy.value || !selected.value) return;
  busy.value = true;
  try {
    const reply = await syncRestore({
      action: "retire",
      email: email.value,
      selected: selected.value,
    });
    if (reply.kind !== "retired") throw new Error();
    await show("destination");
  } catch (cause) {
    report(cause);
  } finally {
    busy.value = false;
  }
  if (!error.value) await chooseFolder(true);
}

async function dismissError() {
  error.value = "";
  await nextTick();
  if (step.value === "paused") resumeButton.value?.focus();
  if (step.value === "checkingAccess" || step.value === "approvalPending") {
    checkAccessButton.value?.focus();
  }
}

async function back() {
  if (busy.value || signIn.value || error.value) return;
  if (step.value === "destination" && existing.value) {
    await show("existing");
    return;
  }
  if (step.value === "catalog" || (initialCopy && step.value !== "key"))
    emit("close");
  else if (step.value === "key") await show("access");
  else {
    await show("catalog");
    selectionTrigger?.focus();
  }
}
defineExpose({ back });
</script>

<template>
  <SyncSignIn
    v-if="signIn"
    setup
    :choose="!!email"
    @close="emit('close')"
    @continue="loadCatalog($event)"
  />
  <section v-else class="restore" :aria-labelledby="`${id}-title`">
    <header class="restore-heading">
      <SituateIconButton
        icon="back"
        :label="
          t(
            step === 'catalog'
              ? 'syncRestore.backToWorkspaces'
              : 'workspace.back',
          )
        "
        :disabled="busy"
        @click="back"
      />
      <h1 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{ t("syncRestore.bring") }}
      </h1>
    </header>
    <p class="restore-account" data-localization-content="user">{{ email }}</p>
    <SyncIdentity
      v-if="selected && step !== 'catalog'"
      class="restore-selection"
      kind="workspace"
      :name="copyName(selected.copy)"
    />
    <template v-if="step === 'catalog'">
      <h2>{{ t("syncRestore.syncedWorkspaces") }}</h2>
      <p v-if="catalog?.copies.length">{{ t("syncRestore.identifyCopy") }}</p>
      <ul v-if="catalog?.copies.length" class="restore-catalog">
        <li v-for="copy in catalog.copies" :key="copy">
          <SyncIdentity kind="workspace" :name="copyName(copy)" />
          <SituateButton
            variant="secondary"
            size="small"
            :aria-label="
              t('syncRestore.selectNamedCopy', { id: copyName(copy) })
            "
            :disabled="busy"
            @click="selectCopy(copy, $event)"
          >
            {{ t("syncRestore.selectCopy") }}
          </SituateButton>
        </li>
      </ul>
      <p v-else-if="catalog && !catalog.next">
        {{ t("syncRestore.noCopies") }}
      </p>
      <div class="restore-actions">
        <SituateButton v-if="!catalog && !busy" @click="loadCatalog(email)">{{
          t("navigation.retry")
        }}</SituateButton>
        <SituateButton
          v-if="catalog?.next"
          variant="secondary"
          :disabled="busy"
          @click="loadCatalog(email, true)"
          >{{ t("syncRestore.moreCopies") }}</SituateButton
        >
        <SituateButton
          variant="ghost"
          :disabled="busy"
          @click="
            initialAccount = undefined;
            signIn = true;
          "
          >{{ t("syncRestore.changeAccount") }}</SituateButton
        >
      </div>
    </template>
    <template
      v-else-if="step === 'checkingAccess' || step === 'approvalPending'"
    >
      <template v-if="step === 'approvalPending'">
        <h2>{{ t("syncRestore.approvalPending") }}</h2>
        <p>{{ t("syncRestore.approvalPendingHelp") }}</p>
      </template>
      <SituateButton
        v-if="!busy"
        ref="checkAccessButton"
        @click="access(false)"
        >{{
          t(
            step === "approvalPending"
              ? "syncRestore.checkApproval"
              : "navigation.retry",
          )
        }}</SituateButton
      >
    </template>
    <template v-else-if="step === 'access'">
      <h2>{{ t("syncRestore.unlockTitle") }}</h2>
      <SyncPairingChooser
        v-if="selected && approvingDevices?.length"
        :key="selected.copy"
        :email="email"
        :selected="selected"
        :devices="approvingDevices"
        :names="catalog ?? undefined"
        @admitted="admitted"
      />
      <SituateButton
        :variant="approvingDevices?.length ? 'secondary' : 'primary'"
        :disabled="busy"
        @click="show('key')"
        >{{ t("syncRestore.useKey") }}</SituateButton
      >
      <SituateDisclosure
        class="restore-help"
        :label="t('syncRestore.cantUnlock')"
      >
        <p>{{ t("syncRestore.keyHelp") }}</p>
      </SituateDisclosure>
    </template>
    <form
      v-else-if="step === 'key'"
      class="restore-form"
      @submit.prevent="access(true)"
    >
      <SituateField
        :label="t('syncRestore.key')"
        :error="invalidKey ? t('syncRestore.keyRejected') : undefined"
        announce
        v-slot="{ controlAttrs }"
      >
        <SituateInput
          v-bind="controlAttrs"
          ref="keyField"
          v-model="key"
          required
          type="password"
          autocomplete="off"
          :readonly="busy"
          @update:model-value="invalidKey = false"
        />
      </SituateField>
      <SituateButton type="submit" :disabled="busy">{{
        t("syncRestore.unlock")
      }}</SituateButton>
    </form>
    <div v-else-if="step === 'existing' && existing" class="restore-form">
      <h2>{{ t("syncRestore.existingTitle") }}</h2>
      <p data-localization-content="user">{{ existing.folder }}</p>
      <p>{{ t("syncRestore.separateCopyHelp") }}</p>
      <div class="restore-actions">
        <SituateButton :disabled="busy" @click="openExisting">{{
          t("syncRestore.openExisting")
        }}</SituateButton>
        <SituateButton variant="secondary" :disabled="busy" @click="admitted">{{
          t("syncRestore.newCopy")
        }}</SituateButton>
      </div>
    </div>
    <form
      v-else-if="step === 'destination' && !downloading"
      class="restore-form"
      @submit.prevent="download"
    >
      <h2>{{ t("syncRestore.downloadTitle") }}</h2>
      <p>{{ t("syncRestore.separateFolder") }}</p>
      <SituateField
        :label="t('syncRestore.folderName')"
        :error="
          invalidName && nameError(name)
            ? localizeError(nameError(name))
            : undefined
        "
        announce
        v-slot="{ controlAttrs }"
      >
        <SituateInput
          v-bind="controlAttrs"
          v-model="name"
          required
          :readonly="busy"
          autocomplete="off"
        />
      </SituateField>
      <div class="restore-destination">
        <div>
          <strong>{{ t("syncRestore.saveIn") }}</strong>
          <p v-if="parent" data-localization-content="user">
            {{ parent.display }}
          </p>
        </div>
        <SituateButton
          ref="folderButton"
          type="button"
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="chooseFolder(true)"
          >{{ t("workspace.choose") }}</SituateButton
        >
      </div>
      <div v-if="path" class="restore-path">
        <strong>{{ t("syncRestore.newFolder") }}</strong>
        <p data-localization-content="user">{{ path }}</p>
      </div>
      <SituateButton type="submit" :disabled="!parent || busy">{{
        t("syncRestore.download")
      }}</SituateButton>
    </form>
    <template v-else>
      <h2>
        {{ t(downloading ? "syncRestore.downloading" : "syncRestore.paused") }}
      </h2>
      <p data-localization-content="user">{{ path }}</p>
      <SituateProgress
        v-if="downloading"
        :label="t('syncRestore.downloading')"
      />
      <div v-else class="restore-actions">
        <SituateButton ref="resumeButton" :disabled="busy" @click="download">{{
          t("syncRestore.resume")
        }}</SituateButton>
        <SituateButton
          v-if="canRetire"
          variant="secondary"
          :disabled="busy"
          @click="retire"
          >{{ t("syncRestore.chooseDifferentFolder") }}</SituateButton
        >
      </div>
    </template>
    <p v-if="busy && !downloading" role="status">
      {{ t("workspace.working") }}
    </p>
  </section>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="dismissError"
  >
    <template
      v-if="
        error === 'syncRestore.signInAgain' ||
        error === 'syncRestore.accountChanged'
      "
      #actions
    >
      <SituateButton
        @click="
          error = '';
          initialAccount = undefined;
          signIn = true;
        "
        >{{ t("syncPilot.signIn") }}</SituateButton
      >
    </template>
  </ErrorDialog>
</template>

<style scoped>
.restore-selection {
  margin-block-end: var(--situate-space-2);
}
.restore {
  padding: clamp(var(--situate-space-4), 5vw, var(--situate-space-8));
  inline-size: min(100%, 42rem);
  margin-inline: auto;
  overflow-wrap: anywhere;
}
.restore-heading,
.restore-destination,
.restore-catalog li,
.restore-actions {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
}
.restore-heading h1,
.restore-form h2,
.restore-form p {
  margin: 0;
}
.restore-catalog,
.restore-form {
  display: grid;
  gap: var(--situate-space-3);
}
.restore-form {
  justify-items: start;
}
.restore-catalog {
  list-style: none;
  padding: 0;
}
.restore-destination,
.restore-catalog li {
  justify-content: space-between;
  flex-wrap: wrap;
  inline-size: 100%;
  border-block-end: 1px solid var(--situate-line);
  padding-block-end: var(--situate-space-2);
}
.restore-actions {
  flex-wrap: wrap;
}
.restore-help {
  margin-block-start: var(--situate-space-3);
}
.restore-form :deep(.situate-field) {
  inline-size: 100%;
}
</style>
