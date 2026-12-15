<script setup lang="ts">
import { t, localizeError, localizeProvidedText } from "@situate/localization";
import {
  computed,
  defineAsyncComponent,
  nextTick,
  onMounted,
  ref,
  shallowRef,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import {
  SituateDialog,
  SituateButton,
  SituateDialogActions,
  SituateIconButton,
  SituateMenu,
  SituateDisclosure,
} from "@situate/ui";
import wordmark from "../../../../design/brand/assets/wordmark.svg";
import bend from "../../../../design/brand/bend/svg/wave-welcome.svg";
import WorkspaceCreateForm from "./WorkspaceCreateForm.vue";
import WorkspaceRow from "./WorkspaceRow.vue";
import { analyticsPreference } from "../analytics/runtime";
import ExperimentalFeatures from "../synchronization/ExperimentalFeatures.vue";
import SyncAccountSettings from "../synchronization/SyncAccountSettings.vue";
import SyncRestore from "../synchronization/SyncRestore.vue";
import {
  syncRestore,
  type RestoreAccount,
  type RestoreCopy,
} from "../synchronization/restore";
import { useSyncPilot } from "../synchronization/pilot";
import {
  displayWorkspaceName,
  type RunAction,
  type Snapshot,
  type Workspace,
} from "./api";
import "./workspace-entry.css";
import { accentStyle, type Accent } from "../settings/accents";
const loadSetupFrame = () => import("../onboarding/SetupFrame.vue");
const SetupFrame = defineAsyncComponent(loadSetupFrame);
const SyncChooserManagement = defineAsyncComponent(
  () => import("../synchronization/SyncChooserManagement.vue"),
);
const OnboardingWelcome = defineAsyncComponent(
  () => import("../onboarding/OnboardingWelcome.vue"),
);

const props = defineProps<{
  state: Snapshot;
  run: RunAction;
  busy: boolean;
  error: unknown;
  inert?: boolean;
  beginCreation?: boolean;
}>();
const emit = defineEmits<{
  back: [];
  opened: [];
  accent: [accent: Accent];
  analytics: [];
  "creation-started": [];
}>();
const firstDayCreation = computed(
  () => props.state.firstDayCreation ?? !props.state.mobile,
);
const creating = ref(false);
const welcome = ref(false);
const motionPaused = ref(false);
const creationAccent = ref<Accent>("violet");
function selectAccent(accent: Accent) {
  creationAccent.value = accent;
  emit("accent", accent);
}
function finishWelcome() {
  welcome.value = false;
}
function focusCreation() {
  document.getElementById("create-title")?.focus({ preventScroll: true });
}
function hideWelcome(element: Element) {
  element.setAttribute("inert", "");
  element.setAttribute("aria-hidden", "true");
}
const removing = ref<Workspace | null>(null);
const confirmationControl = useTemplateRef<InstanceType<typeof SituateDialog>>(
  "confirmationControl",
);
const confirmation = computed(() => confirmationControl.value?.element);
const createButtonControl = useTemplateRef<InstanceType<typeof SituateButton>>(
  "createButtonControl",
);
const createButton = computed(() => createButtonControl.value?.element);
const openingFailure = shallowRef<{
  error: unknown;
  action: "pick" | "open" | "regrant";
  id?: string;
}>();
const openingErrorOpen = ref(false);
const openingErrorId = useId();
watch(
  () => props.error,
  (error) => {
    if (openingFailure.value && error !== openingFailure.value.error) {
      openingErrorOpen.value = false;
      openingFailure.value = undefined;
    }
  },
);
let openOrigin: HTMLElement | null = null;
async function dismissOpeningError(): Promise<void> {
  openingErrorOpen.value = false;
  await nextTick();
  if (openOrigin?.isConnected) openOrigin.focus();
  else createButton.value?.focus();
}
const {
  enabled: pilotEnabled,
  available: syncAvailable,
  setEnabled: setPilotEnabled,
} = useSyncPilot(() => !props.state.mobile);
const restoreAvailable = ref(false);
const restoring = ref(false);
const management = ref<"account" | "copy">();
const accountFocus = ref<string>();
const accountHeading = useTemplateRef<HTMLElement>("accountHeading");
const restoreAccount = shallowRef<RestoreAccount | RestoreCopy>();
function downloadBeforeDeletion(account: RestoreAccount | RestoreCopy) {
  restoreAccount.value = account;
  restoring.value = true;
}
const restoreView =
  useTemplateRef<InstanceType<typeof SyncRestore>>("restoreView");
const restoreButton =
  useTemplateRef<InstanceType<typeof SituateButton>>("restoreButton");
watch(
  pilotEnabled,
  async (enabled, _, onCleanup) => {
    restoreAvailable.value = false;
    if (!enabled) {
      management.value = undefined;
      return;
    }
    let current = true;
    onCleanup(() => {
      current = false;
    });
    const reply = await syncRestore({ action: "availability" }).catch(
      () => null,
    );
    if (current && reply?.kind === "availability")
      restoreAvailable.value = reply.available;
  },
  { immediate: true },
);
async function closeRestore() {
  restoring.value = false;
  restoreAccount.value = undefined;
  await nextTick();
  if (!management.value) restoreButton.value?.focus();
  else accountHeading.value?.focus();
}
async function openManagement(page: "account" | "copy", email?: string) {
  accountFocus.value = email;
  closeAppMenu();
  management.value = page;
  await nextTick();
  accountHeading.value?.focus();
}
const experimental = ref(false);
async function closeSettings() {
  if (experimental.value) experimental.value = false;
  else management.value = undefined;
  await nextTick();
  appMenuTrigger.value?.focus();
}
const appMenuOpen = ref(false);
const appMenuId = useId();
const appMenuTrigger =
  useTemplateRef<InstanceType<typeof SituateIconButton>>("appMenuTrigger");
const appMenuFocus = ref<"first" | "last">("first");
function showAppMenu(last = false): void {
  appMenuFocus.value = last ? "last" : "first";
  appMenuOpen.value = true;
}
const rows = new Map<string, InstanceType<typeof WorkspaceRow>>();
const known = computed(() =>
  props.state.known.filter((k) => !props.state.open.some((o) => o.id === k.id)),
);
const empty = computed(
  () => !props.state.known.length && !props.state.open.length,
);
const sections = computed(() =>
  props.state.mobile
    ? [
        {
          id: "open",
          title: t("workspace.openWorkspaces"),
          items: props.state.open,
        },
        {
          id: "known",
          title: t("workspace.yourWorkspaces"),
          items: known.value,
        },
      ].filter((section) => section.items.length)
    : [
        {
          id: "known",
          title: t("workspace.yourWorkspaces"),
          items: [
            ...props.state.known,
            ...props.state.open.filter(
              (o) => !props.state.known.some((k) => k.id === o.id),
            ),
          ],
        },
      ],
);
let removeOrigin: string | null = null;
async function showCreation(): Promise<void> {
  await loadSetupFrame();
  creating.value = true;
  welcome.value = !(props.state.mobile && firstDayCreation.value);
  motionPaused.value = false;
  creationAccent.value = "violet";
  await nextTick();
  document.getElementById("create-title")?.focus();
}
async function cancelCreation(): Promise<void> {
  creating.value = false;
  welcome.value = false;
  await nextTick();
  createButton.value?.focus();
}
async function open(
  action: "pick" | "open" | "regrant",
  id?: string,
  origin: EventTarget | null = document.activeElement,
): Promise<void> {
  openOrigin = origin instanceof HTMLElement ? origin : null;
  openingErrorOpen.value = false;
  openingFailure.value = undefined;
  if (await props.run(action, id)) {
    creating.value = false;
    emit("opened");
  } else if (props.error) {
    openingFailure.value = { error: props.error, action, id };
    openingErrorOpen.value = true;
  }
}
async function askRemoval(workspace: Workspace): Promise<void> {
  removeOrigin = workspace.id;
  removing.value = workspace;
  await nextTick();
  confirmation.value?.showModal();
}
function cancelRemoval(): void {
  confirmation.value?.close();
  removing.value = null;
  if (removeOrigin) rows.get(removeOrigin)?.focus();
}
async function remove(): Promise<void> {
  if (!removing.value) return;
  const index = sections.value
    .flatMap((section) => section.items)
    .findIndex((item) => item.id === removing.value?.id);
  if (await props.run("remove", removing.value.id)) {
    const id = removing.value.id;
    confirmation.value?.close();
    removing.value = null;
    await nextTick();
    const remaining = sections.value.flatMap((section) => section.items);
    const neighbor = remaining[Math.min(index, remaining.length - 1)];
    const row = rows.get(id) ?? (neighbor ? rows.get(neighbor.id) : undefined);
    if (row) row.focus();
    else createButton.value?.focus();
  }
}
function closeAppMenu(): void {
  appMenuOpen.value = false;
}
function back(): boolean {
  if (restoring.value) {
    void restoreView.value?.back();
    return true;
  }
  if (openingErrorOpen.value) {
    void dismissOpeningError();
    return true;
  }
  if (props.busy) return true;
  if (confirmation.value?.open) {
    cancelRemoval();
    return true;
  }
  if (appMenuOpen.value) {
    closeAppMenu();
    return true;
  }
  for (const row of rows.values()) {
    if (row.back()) return true;
  }
  if (creating.value) {
    void cancelCreation();
    return true;
  }
  if (props.state.current) {
    emit("back");
    return true;
  }
  return false;
}
onMounted(async () => {
  if (!props.beginCreation) return;
  await showCreation();
  emit("creation-started");
});
defineExpose({ back });
</script>

<template>
  <div
    v-if="creating"
    class="setup-entry-host"
    :inert="inert || undefined"
    :class="{ 'motion-still': motionPaused }"
  >
    <Transition
      name="setup-entry"
      :duration="{ enter: 640, leave: 360 }"
      @before-leave="hideWelcome"
    >
      <OnboardingWelcome
        v-if="welcome"
        :paused="motionPaused"
        @toggle="motionPaused = !motionPaused"
        @finished="finishWelcome"
      />
      <SetupFrame
        v-else
        class="setup-entry-destination"
        :first-day="firstDayCreation"
        @vue:mounted="focusCreation"
        continuous
        :step="0"
        :paused="motionPaused"
        :style="{
          ...accentStyle(creationAccent),
          '--setup-accent': `var(--situate-${creationAccent === 'violet' ? 'violet-deep' : creationAccent})`,
        }"
        :progress-reveal="1"
        labelledby="create-title"
      >
        <div class="workspace-entry setup-create">
          <WorkspaceCreateForm
            :run="run"
            :busy="busy"
            :operation-error="openingFailure ? undefined : error"
            @cancel="cancelCreation"
            @opened="
              creating = false;
              emit('opened');
            "
            @open="open('pick', undefined, $event.currentTarget)"
            @accent="selectAccent"
          />
        </div>
      </SetupFrame>
    </Transition>
  </div>
  <main
    v-else
    class="workspace-entry"
    :inert="inert || undefined"
    :class="{ 'mobile-entry': state.mobile }"
  >
    <div
      class="workspace-window"
      :class="{ 'compact-entry': empty && !restoring }"
    >
      <header class="entry-titlebar">
        <img
          :src="wordmark"
          :alt="t('navigation.situate')"
          width="110"
          height="34"
        />
        <div v-if="!restoring" class="entry-titlebar-actions">
          <SituateButton
            variant="plain"
            v-if="state.current"
            type="button"
            class="entry-back"
            :disabled="busy"
            @click="emit('back')"
          >
            {{ t("workspace.back") }}
          </SituateButton>
          <SituateIconButton
            v-if="!state.mobile"
            ref="appMenuTrigger"
            class="entry-app-menu"
            icon="more"
            :label="t('workspace.applicationActions')"
            aria-haspopup="menu"
            :aria-expanded="appMenuOpen"
            :aria-controls="appMenuId"
            :popovertarget="appMenuId"
            @click.prevent="appMenuOpen ? closeAppMenu() : showAppMenu()"
            @keydown.down.prevent="showAppMenu()"
            @keydown.up.prevent="showAppMenu(true)"
          />
          <SituateMenu
            v-if="!state.mobile"
            :id="appMenuId"
            :open="appMenuOpen"
            :anchor="appMenuTrigger?.element"
            :initial-focus="appMenuFocus"
            :label="t('workspace.applicationActions')"
            @close="closeAppMenu"
          >
            <SituateButton
              v-if="analyticsPreference !== null"
              variant="plain"
              type="button"
              role="menuitem"
              tabindex="-1"
              @click="
                closeAppMenu();
                emit('analytics');
              "
            >
              {{ t("settings.analytics.title") }}
            </SituateButton>
            <SituateButton
              v-if="syncAvailable"
              variant="plain"
              type="button"
              role="menuitem"
              tabindex="-1"
              aria-haspopup="dialog"
              @click="
                closeAppMenu();
                experimental = true;
              "
            >
              {{ t("syncPilot.experimentalFeatures") }}
            </SituateButton>
            <SituateButton
              v-if="pilotEnabled"
              variant="plain"
              type="button"
              role="menuitem"
              tabindex="-1"
              @click="openManagement('account')"
            >
              {{ t("syncPilot.account") }}
            </SituateButton>
            <SituateButton
              v-if="restoreAvailable && !restoring"
              variant="plain"
              type="button"
              role="menuitem"
              tabindex="-1"
              @click="openManagement('copy')"
              >{{ t("syncSetup.title") }}</SituateButton
            >
            <SituateButton
              variant="plain"
              type="button"
              :disabled="busy"
              role="menuitem"
              tabindex="-1"
              @click="run('quit')"
            >
              {{ t("workspace.quitSituate") }}
            </SituateButton>
          </SituateMenu>
        </div>
      </header>
      <SyncRestore
        v-if="restoring"
        ref="restoreView"
        :initial-account="restoreAccount"
        @close="closeRestore"
        @opened="
          restoring = false;
          management = undefined;
          restoreAccount = undefined;
          emit('opened');
        "
      />
      <section
        v-else-if="management === 'account' && pilotEnabled"
        class="entry-account"
      >
        <header>
          <h2 tabindex="-1" ref="accountHeading">
            {{ t("syncPilot.account") }}
          </h2>
          <SituateButton
            size="small"
            variant="secondary"
            @click="closeSettings"
            >{{ t("workspace.close") }}</SituateButton
          >
        </header>
        <SyncAccountSettings
          :initial-email="accountFocus"
          :can-download="restoreAvailable"
          @download="downloadBeforeDeletion"
        />
      </section>
      <SyncChooserManagement
        v-else-if="management === 'copy' && restoreAvailable"
        @close="closeSettings"
        @account="openManagement('account', $event)"
        @download="downloadBeforeDeletion"
      />
      <div v-else class="entry-layout" :class="{ 'without-list': empty }">
        <aside
          v-if="!empty"
          class="workspace-lists"
          :aria-label="t('workspace.workspacesOnThisDevice')"
        >
          <section
            v-for="section in sections"
            :key="section.id"
            :aria-label="section.title"
          >
            <div class="list-heading">
              <h2>{{ section.title }}</h2>
              <span v-if="!state.mobile">{{
                t("workspace.onThisDevice")
              }}</span>
            </div>
            <ul>
              <WorkspaceRow
                v-for="workspace in section.items"
                :key="workspace.id"
                :ref="
                  (value) => {
                    if (value)
                      rows.set(
                        workspace.id,
                        value as InstanceType<typeof WorkspaceRow>,
                      );
                    else rows.delete(workspace.id);
                  }
                "
                :workspace="workspace"
                :open="state.open.some((o) => o.id === workspace.id)"
                :listed="state.known.some((k) => k.id === workspace.id)"
                :current="state.current?.id === workspace.id"
                :mobile="state.mobile"
                :busy="busy"
                @open="open('open', workspace.id, $event.currentTarget)"
                @close="run('close', workspace.id)"
                @remove="askRemoval(workspace)"
              />
            </ul>
          </section>
        </aside>
        <section class="entry-content" aria-labelledby="entry-title">
          <div class="entry-welcome">
            <div>
              <p class="entry-eyebrow">
                {{ t("workspace.aPlaceForYourOwnWayOfWorking") }}
              </p>
              <h1 id="entry-title">
                {{
                  empty
                    ? t("workspace.welcomeToSituate")
                    : t("workspace.whereWouldYouLikeToBegin")
                }}
              </h1>
              <p>
                {{
                  empty
                    ? t(
                        "workspace.keepYourTasksKnowledgeAndDocumentsTogetherInA",
                      )
                    : t("workspace.returnToAWorkspaceOrMakeRoomForSomething")
                }}
              </p>
            </div>
            <img
              v-if="empty && !error && !state.failures.length"
              :src="bend"
              alt=""
              width="128"
              height="128"
            />
          </div>
          <div
            class="entry-actions"
            :aria-label="t('workspace.workspaceActions')"
          >
            <SituateButton
              variant="plain"
              ref="createButtonControl"
              type="button"
              class="entry-action primary-choice"
              :disabled="busy"
              @click="showCreation"
            >
              <span class="action-icon" aria-hidden="true">＋</span>
              <span
                ><strong>{{ t("workspace.createAWorkspace") }}</strong
                ><small>{{
                  t("workspace.startFreshInANewFolderOnThisDevice")
                }}</small></span
              >
              <span aria-hidden="true">→</span>
            </SituateButton>
            <SituateButton
              variant="plain"
              type="button"
              class="entry-action"
              :disabled="busy"
              @click="open('pick', undefined, $event.currentTarget)"
            >
              <span class="action-icon" aria-hidden="true">↗</span>
              <span
                ><strong>{{ t("workspace.openAWorkspace") }}</strong
                ><small>{{
                  t("workspace.chooseAnExistingSituateWorkspaceFolder")
                }}</small></span
              >
              <span aria-hidden="true">→</span>
            </SituateButton>
            <SituateButton
              v-if="restoreAvailable"
              ref="restoreButton"
              variant="plain"
              type="button"
              class="entry-action"
              :disabled="busy"
              @click="restoring = true"
            >
              <span class="action-icon" aria-hidden="true">⇄</span>
              <span
                ><strong>{{ t("syncRestore.bring") }}</strong
                ><small>{{ t("syncRestore.bringHelp") }}</small></span
              >
              <span aria-hidden="true">→</span>
            </SituateButton>
          </div>
          <p v-if="error && !openingFailure" role="alert" class="entry-error">
            {{ localizeError(error) }}
          </p>
          <section
            v-if="state.failures.length"
            class="restore-failures"
            :aria-label="t('workspace.workspacesThatNeedAttention')"
          >
            <h2>{{ t("navigation.someWorkspacesCouldntBeReopened") }}</h2>
            <SituateDisclosure :label="t('navigation.review')">
              <div
                v-for="failure in state.failures"
                :key="failure.location.id"
                class="restore-failure"
              >
                <strong data-localization-content="user">{{
                  displayWorkspaceName(failure.location)
                }}</strong>
                <p class="location" data-localization-content="user">
                  {{ localizeProvidedText(failure.location.display) }}
                </p>
                <p>{{ localizeError(failure.message) }}</p>
                <SituateButton
                  variant="secondary"
                  size="small"
                  type="button"
                  :disabled="busy"
                  @click="
                    open('open', failure.location.id, $event.currentTarget)
                  "
                >
                  {{ t("navigation.retry") }}
                </SituateButton>
                <SituateButton
                  variant="secondary"
                  size="small"
                  type="button"
                  :disabled="busy"
                  @click="
                    open('regrant', failure.location.id, $event.currentTarget)
                  "
                >
                  {{ t("workspace.grantAccess") }}
                </SituateButton>
                <SituateButton
                  variant="secondary"
                  size="small"
                  type="button"
                  :disabled="busy"
                  @click="run('close', failure.location.id)"
                >
                  {{ t("workspace.closeWorkspace") }}
                </SituateButton>
              </div>
            </SituateDisclosure>
          </section>
        </section>
      </div>
      <p class="operation-status" role="status">
        {{ busy ? t("workspace.working") : "" }}
      </p>
    </div>
    <ExperimentalFeatures
      v-if="experimental && syncAvailable"
      :enabled="pilotEnabled"
      :set-enabled="setPilotEnabled"
      @close="closeSettings"
    />
    <SituateDialog
      ref="confirmationControl"
      class="removal-dialog"
      aria-labelledby="remove-title"
      aria-describedby="remove-description"
      @cancel.prevent="cancelRemoval"
    >
      <template v-if="removing">
        <h2 id="remove-title">{{ t("workspace.removeFromYourList") }}</h2>
        <p>
          <strong data-localization-content="user">{{
            displayWorkspaceName(removing)
          }}</strong>
        </p>
        <p id="remove-description">
          {{ t("workspace.theWorkspaceFolderAndItsFilesWillNotBe") }}
        </p>
        <p v-if="state.open.some((o) => o.id === removing?.id)">
          {{ t("workspace.thisWorkspaceWillRemainOpen") }}
        </p>
        <p v-if="error" class="entry-error" role="alert">
          {{ localizeError(error) }}
        </p>
        <SituateDialogActions
          ><SituateButton
            variant="secondary"
            type="button"
            autofocus
            :disabled="busy"
            @click="cancelRemoval"
          >
            {{ t("workspace.keepInList") }}
          </SituateButton>
          <SituateButton variant="danger" :disabled="busy" @click="remove">{{
            t("workspace.removeFromList")
          }}</SituateButton>
        </SituateDialogActions>
      </template>
    </SituateDialog>
  </main>
  <SituateDialog
    v-if="openingFailure"
    :open="openingErrorOpen"
    :aria-labelledby="`${openingErrorId}-title`"
    :aria-describedby="`${openingErrorId}-description`"
    @cancel.prevent="dismissOpeningError"
  >
    <template #header>
      <h2 :id="`${openingErrorId}-title`">
        {{ t("workspace.couldntOpenTheWorkspace") }}
      </h2>
    </template>
    <p :id="`${openingErrorId}-description`">
      {{ localizeError(openingFailure.error) }}
    </p>
    <template #actions>
      <SituateButton variant="secondary" autofocus @click="dismissOpeningError">
        {{ t("workspace.close") }}
      </SituateButton>
      <SituateButton
        :disabled="busy"
        @click="open(openingFailure.action, openingFailure.id, openOrigin)"
      >
        {{ t("navigation.retry") }}
      </SituateButton>
    </template>
  </SituateDialog>
</template>

<style scoped>
.entry-account {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  align-content: start;
  gap: var(--situate-space-4);
  padding: var(--situate-space-5);
  overflow: auto;
}
.entry-account header {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--situate-space-3);
}
.entry-account h2 {
  margin: 0;
}
.setup-entry-host {
  container-type: size;
  padding-bottom: var(--app-safe-area-bottom, env(safe-area-inset-bottom, 0px));
  position: relative;
  width: 100%;
  height: 100%;
  min-height: 0;
  overflow: hidden;
  background: var(--situate-paper);
}
.setup-entry-host > .setup-entry-leave-active {
  position: absolute;
  inset: 0;
  z-index: 1;
  pointer-events: none;
  transition: opacity 360ms cubic-bezier(0.22, 0.7, 0.25, 1);
}
.setup-entry-leave-to {
  opacity: 0;
}
.setup-entry-enter-active {
  --entry-ease: cubic-bezier(0.22, 0.7, 0.25, 1);
}
.setup-entry-enter-active :deep(.frame-header) {
  animation: entry-settle 360ms var(--entry-ease) both;
}
.setup-entry-enter-active :deep(.progress-reveal) {
  animation: entry-settle 420ms 60ms var(--entry-ease) both;
}
.setup-entry-enter-active :deep(.frame-art) {
  animation: entry-settle 560ms 80ms var(--entry-ease) both;
}
.setup-entry-enter-active :deep(.setup-panel) {
  animation: entry-settle 520ms 120ms var(--entry-ease) both;
}
.setup-entry-destination :deep(.setup-panel:has(input:focus, button:focus)) {
  animation: none;
}
@keyframes entry-settle {
  from {
    opacity: 0;
    transform: translateY(10px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}
.motion-still .setup-entry-leave-active {
  transition: none;
  opacity: 0;
}
.motion-still .setup-entry-enter-active :deep(*) {
  animation: none;
}
@media (prefers-reduced-motion: reduce) {
  .setup-entry-leave-active {
    transition: none;
    opacity: 0;
  }
  .setup-entry-enter-active :deep(*) {
    animation: none;
  }
}
.setup-entry-host > .setup-entry-destination {
  display: flex;
  flex-direction: column;
  overflow: clip;
}
.setup-entry-destination :deep(.frame-stage) {
  grid-template-rows: minmax(0, 1fr);
  flex: 1;
  min-height: 0;
  width: 100%;
}
.setup-entry-host .setup-entry-destination :deep(.setup-panel) {
  height: 100%;
  min-height: 0;
  overflow: clip;
}
.setup-create {
  display: flex;
  flex-direction: column;
  min-height: 0;
  height: 100%;
  padding: 0;
  background: transparent;
}
.setup-create :deep(.entry-layout) {
  display: block;
  overflow: auto;
  padding: var(--situate-space-1-5);
  margin: calc(-1 * var(--situate-space-1-5))
    calc(-1 * var(--situate-space-1-5)) 0;
}
.setup-create :deep(.creation) {
  padding: 0;
  max-width: none;
}
.setup-create :deep(.creation h1) {
  font-size: clamp(28px, 3vw, 40px);
  line-height: 1.12;
  margin: var(--situate-space-2) 0;
}
.setup-create :deep(.entry-eyebrow) {
  color: var(--situate-muted);
}
.setup-create :deep(.appearance-colors) {
  margin: 0 0 var(--situate-space-2);
}
.setup-create :deep(.directory-field) {
  margin-bottom: 0;
}
.setup-create :deep(.entry-help) {
  margin-bottom: var(--situate-space-3);
}
.setup-create :deep(.appearance-option) {
  margin: 0;
}
.setup-create :deep(.form-actions) {
  padding: var(--situate-space-3) 0 0;
  margin-top: 0;
}
.setup-create :deep(.form-actions .entry-primary) {
  background: var(--setup-accent);
  color: var(--situate-accent-on);
  border-color: var(--situate-ink);
}
.setup-create :deep(.form-actions .entry-primary:disabled) {
  background: var(--situate-muted);
  color: var(--situate-surface);
}
.setup-create
  :deep(
    input:not([type="radio"]):focus:where(
        html:not([data-input-modality="pointer"]) *
      )
  ) {
  outline: var(--situate-stroke-focus) solid var(--situate-ink);
  box-shadow: inset 0 0 0 6px var(--setup-accent);
  outline-offset: var(--situate-focus-offset);
}
@media (max-width: 700px) {
  .setup-entry-destination :deep(.frame-stage:where(:not(.quiet-stage))) {
    grid-template-rows: auto minmax(0, 1fr);
  }
  .setup-entry-destination :deep(.frame-art) {
    width: min(32vw, 120px);
  }
}
@container (max-height: 500px) {
  .setup-entry-host > .setup-entry-destination {
    padding-block: var(--situate-space-3);
  }
  .setup-entry-destination :deep(.frame-stage) {
    margin-top: var(--situate-space-3);
  }
  .setup-entry-destination :deep(.setup-panel) {
    padding: var(--situate-space-3);
  }
  .setup-entry-destination :deep(.setup-steps) {
    margin-top: var(--situate-space-3);
    padding-bottom: 0;
  }
}
@container (max-width: 700px) and (max-height: 500px) {
  .setup-create :deep(.creation h1) {
    font-size: var(--situate-text-lead);
  }
}
@container (max-width: 700px) and (max-height: 600px) {
  .setup-entry-destination :deep(.frame-stage) {
    grid-template-rows: minmax(0, 1fr);
  }
  .setup-entry-destination :deep(.frame-art) {
    display: none;
  }
}
.setup-create :deep(.path-preview) {
  border-left: 4px solid var(--setup-accent);
  background: color-mix(
    in srgb,
    var(--setup-accent) 10%,
    var(--situate-surface)
  );
}
</style>
