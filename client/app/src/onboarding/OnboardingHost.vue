<script setup lang="ts">
import "@situate/localization/onboarding";
import { listenInWindow } from "../window-events";
import {
  computed,
  inject,
  onBeforeUnmount,
  onMounted,
  ref,
  useId,
  watch,
} from "vue";
import { creationTransition } from "./creation-transition";
import { localizeError, t } from "@situate/localization";
import { SituateLoading, SituateButton, SituateDialog } from "@situate/ui";
import AiSetup from "../ai/AiSetup.vue";
import ChatModelPicker from "../ai/ChatModelPicker.vue";
import ChatPane from "../components/ChatPane.vue";
import { getStatus, selectChatModel, type Status } from "../ai/api";
import { workspaceChat } from "../ai/chat";
import { ownsDictation } from "../dictation/runtime";
import { workspaceUi } from "../layout/runtime";
import type { ViewTarget } from "../layout/navigation";
import { filesRequest, type FileDocument } from "../files/api";
import { workspaceSession } from "../files/sessions";
import RenderedFile from "../files/RenderedFile.vue";
import { prepareSceneAudio } from "./scene-audio";
import { onboardingSession } from "./session";
import { checkModelAccess } from "./model-check";
import {
  checkSetupAccess,
  startSetupConversation,
  restoreSetupConversation,
  enterSetupApp,
  recoverSetupQuestion,
  continueSetupSupport,
} from "./agent";
import type { OnboardingRecord } from "./types";
import { canAnswerOnboardingQuestion } from "./questions";
import OnboardingView from "./OnboardingView.vue";
import SetupFrame from "./SetupFrame.vue";
import WorkspaceCreationFrame from "../workspaces/WorkspaceCreationFrame.vue";
import WorkspaceCreateForm from "../workspaces/WorkspaceCreateForm.vue";
import {
  setupDetails,
  updateSetupWorkspace,
  type SetupWorkspace,
} from "../workspaces/api";
import ErrorActions from "../errors/ErrorActions.vue";
import ErrorDialog from "../errors/ErrorDialog.vue";
import FirstDaySetup from "./FirstDaySetup.vue";
import { exampleTarget, firstDaySetupSession } from "./first-day-setup-session";

const props = defineProps<{
  scope: string;
  workspacePath: string;
  workspaceName: string;
  initialFrom?: number;
  resumeAccess?: boolean;
  flow?: "firstDay" | "legacy" | "device";
  notice?: unknown;
  inert?: boolean;
}>();
const emit = defineEmits<{
  enter: [record: OnboardingRecord, firstEntry: boolean];
  "enter-first-day": [firstEntry: boolean];
  "device-done": [scope: string];
  "create-workspace": [];
  "workspace-updated": [scope: string];
  "dismiss-notice": [];
  workspaces: [];
}>();
const session = onboardingSession(props.scope);
const state = session.state;
const status = ref<Status | null>(null);
const resumeAccess = props.resumeAccess;
const ready = ref(false),
  busy = ref(false),
  showAccess = ref(!!props.resumeAccess),
  changingConnection = ref(false),
  modelSaving = ref(false);
const startFailure = ref<unknown>();
const startFailureDismissed = ref(false);
const startFailureId = useId();
const accessCheck = ref<
  "idle" | "checking" | "success" | "failure" | "cancelled"
>("idle");
const accessStatus = computed(
  () =>
    ({
      idle: "",
      checking: t("onboarding.access.checking"),
      success: t("onboarding.access.success"),
      failure: props.flow ? "" : t("onboarding.access.failure"),
      cancelled: t("onboarding.access.cancelled"),
    })[accessCheck.value],
);
const error = ref<unknown>();
const firstDay = firstDaySetupSession(props.scope, (cause) => {
  if (alive) error.value = cause;
});
const setup = ref<InstanceType<typeof AiSetup>>();
const conversationId = ref<string | null>(null);
const reader = ref<FileDocument | null>(null);
function closeReader() {
  readGeneration++;
  reader.value = null;
}
const connected = computed(
  () =>
    !!status.value?.available &&
    !!status.value.selectedModel &&
    !status.value.modelError,
);
const editing = ref<SetupWorkspace>();
const previewAccent = ref<SetupWorkspace["accent"]>("violet");
const returningToAccess = ref(false);
async function backFromAccess() {
  if (changingConnection.value) {
    changingConnection.value = false;
    return;
  }
  if (props.flow !== "firstDay" || busy.value) return;
  busy.value = true;
  try {
    const details = await setupDetails(props.scope);
    if (!alive) return;
    previewAccent.value = details.accent;
    editing.value = details;
  } catch (cause) {
    if (alive) error.value = cause;
  } finally {
    busy.value = false;
  }
}
const creation = inject(creationTransition, undefined);
async function returnToAccess(updatedScope?: string) {
  if (!alive || !editing.value) return;
  await creation?.leave();
  if (!alive) return;
  if (updatedScope) emit("workspace-updated", updatedScope);
  editing.value = undefined;
}
async function saveWorkspace(
  parent: string,
  name: string,
  accent: SetupWorkspace["accent"],
) {
  if (!editing.value || busy.value) return;
  busy.value = true;
  try {
    await firstDay.flush();
    const scope = await updateSetupWorkspace(
      props.scope,
      parent,
      name,
      accent,
      editing.value.revision,
    );
    return scope;
  } finally {
    busy.value = false;
  }
}

const access = computed(() => {
  if (props.flow === "device") return true;
  if (props.flow === "legacy") return false;
  if (props.flow === "firstDay") {
    const stage = firstDay.snapshot.value?.record?.stage;
    if (stage === "complete") return false;
    return (
      stage === "access" ||
      showAccess.value ||
      !connected.value ||
      (accessCheck.value !== "success" &&
        firstDay.snapshot.value?.verified !== true)
    );
  }
  return (
    showAccess.value || !connected.value || state.record?.step === "access"
  );
});
const firstDayStage = computed(() => {
  if (props.flow === "legacy") return "legacy";
  if (props.flow !== "firstDay") return;
  if (access.value) return "access";
  const stage = firstDay.snapshot.value?.record?.stage;
  if (stage === "complete") return "about";
  return stage;
});
const chat = computed(() =>
  conversationId.value
    ? workspaceChat(props.scope, conversationId.value)
    : undefined,
);
const recoverable = computed(
  () =>
    !!chat.value &&
    !chat.value.state.running &&
    !chat.value.state.unsaved &&
    !chat.value.state.questionBusy &&
    !chat.value.state.questions.some(
      (question) =>
        question.status === "pending" && question.context === undefined,
    ) &&
    !["support", "complete"].includes(state.record?.step ?? ""),
);
const chatIdle = computed(
  () =>
    !!chat.value &&
    !chat.value.state.running &&
    !chat.value.state.unsaved &&
    !chat.value.state.questionBusy &&
    !chat.value.state.questionActionPending,
);
const canContinueSupport = computed(
  () =>
    chatIdle.value &&
    !chat.value!.state.attachmentBusy &&
    !ownsDictation(props.scope, conversationId.value!) &&
    chat.value!.state.questions.every(
      (question) =>
        question.status !== "pending" ||
        canAnswerOnboardingQuestion(
          props.scope,
          conversationId.value!,
          question,
        ),
    ),
);
let alive = true,
  readGeneration = 0;
let attempt: AbortController | undefined;
let operation: Promise<void> | undefined;

async function initialize() {
  if (props.flow === "device") {
    status.value = await getStatus(props.scope);
    if (!alive) return;
    ready.value = true;
    if (connected.value) emit("device-done", props.scope);
    return;
  }
  workspaceUi(props.scope);
  await session.load();
  if (!alive) return;
  if (props.flow === "legacy") {
    ready.value = true;
    if (state.record?.entered || state.record?.step === "complete")
      emit("enter-first-day", false);
    return;
  }
  status.value = await getStatus(props.scope);
  if (props.flow === "firstDay") {
    await firstDay.load();
    if (!alive) return;
    if (resumeAccess && firstDay.snapshot.value?.verified)
      returningToAccess.value = true;
    ready.value = true;
    if (firstDay.snapshot.value?.record?.stage === "complete")
      emit("enter-first-day", false);
    return;
  }
  const restored = await restoreSetupConversation(props.scope);
  if (!alive) return;
  conversationId.value = restored?.id ?? null;
  ready.value = true;
}
let catalogUpdate: Promise<void> | undefined;
async function reconcileCatalog() {
  await catalogUpdate;
  if (
    alive &&
    !busy.value &&
    !modelSaving.value &&
    status.value?.catalog?.source === "unknown"
  )
    await refreshSetupStatus();
}
async function refreshSetupStatus() {
  const previous = status.value;
  try {
    const next = await getStatus(props.scope);
    if (alive && status.value === previous && !modelSaving.value)
      status.value = next;
  } catch (cause) {
    if (alive && status.value === previous && !modelSaving.value)
      error.value = cause;
  }
}
async function selectSetupModel(model: string | null) {
  if (!model || modelSaving.value || busy.value) return false;
  modelSaving.value = true;
  returningToAccess.value = false;
  accessCheck.value = "idle";
  try {
    status.value = await selectChatModel(props.scope, model);
    return connected.value;
  } catch (cause) {
    if (alive) error.value = cause;
    return false;
  } finally {
    modelSaving.value = false;
  }
}
async function verifyAccess(signal: AbortSignal) {
  status.value = await getStatus(props.scope);
  signal.throwIfAborted();
  if (!connected.value) throw new Error("onboarding.accessRequired");
  if (props.flow === "device") await checkModelAccess(props.scope, signal);
  else await checkSetupAccess(props.scope, signal);
}
async function perform(
  action:
    | "start"
    | "finish"
    | "support"
    | "pause"
    | "resume"
    | "retry"
    | "access"
    | "recover"
    | "reload-context"
    | "next"
    | "skip"
    | "resume-access"
    | "back"
    | "open",
  signal: AbortSignal,
) {
  if (action === "reload-context" && props.flow === "firstDay") {
    await firstDay.load(true);
    if (alive && firstDay.snapshot.value?.record?.stage === "complete")
      emit("enter-first-day", false);
    return;
  }
  if (action === "retry") {
    if (props.flow) {
      if (!ready.value) await initialize();
      else if (props.flow === "firstDay") await firstDay.flush();
      return;
    }
    await session.retry();
    await chat.value?.retrySave();
    if (!ready.value) await initialize();
    return;
  }
  if (props.flow === "device") {
    if (action !== "access") return;
    await verifyAccess(signal);
    if (alive && !signal.aborted) {
      accessCheck.value = "success";
      emit("device-done", props.scope);
    }
    return;
  }
  await session.flush();
  signal.throwIfAborted();
  const record = state.record;
  if (!record) throw new Error("native.onboarding.storage.invalid");
  if (action === "resume-access" && returningToAccess.value) {
    await firstDay.update({ type: "verified" });
    showAccess.value = false;
    returningToAccess.value = false;
    return;
  }
  if (action === "access") {
    await verifyAccess(signal);
    signal.throwIfAborted();
    if (props.flow === "firstDay") {
      await firstDay.update({ type: "verified" });
    } else {
      accessCheck.value = "success";
      await session.update(
        {
          step: record.step === "access" ? "method" : record.step,
          paused: false,
        },
        signal,
      );
    }
    if (!alive || signal.aborted) return;
    accessCheck.value = "success";
    showAccess.value = false;
  } else if (props.flow === "firstDay") {
    await firstDay.flush();
    signal.throwIfAborted();
    const stage = firstDay.snapshot.value?.record?.stage;
    if (action === "open" && (stage === "about" || stage === "complete")) {
      if (stage === "about")
        await firstDay.update({
          type: "complete",
          context: firstDay.context.value,
        });
      if (alive && !signal.aborted) emit("enter-first-day", stage === "about");
    } else if (action === "next" || action === "back" || action === "skip") {
      const target = exampleTarget(stage, action);
      if (target === "access") {
        returningToAccess.value = true;
        showAccess.value = true;
      } else if (target) {
        await firstDay.update({ type: "navigate", stage: target });
      }
    }
  } else if (action === "start") {
    const started = await startSetupConversation(props.scope, signal);
    if (alive) conversationId.value = started.id;
  } else if (action === "finish") {
    const firstEntry = !record.entered;
    await enterSetupApp(props.scope, signal);
    signal.throwIfAborted();
    emit("enter", structuredClone(state.record!), firstEntry);
  } else if (action === "support") {
    if (!canContinueSupport.value)
      throw new Error("native.onboarding.storage.conflict");
    const { completion } = await continueSetupSupport(
      props.scope,
      structuredClone(record),
      signal,
    );
    void completion.catch((cause) => {
      if (alive) error.value = cause;
    });
  } else if (action === "pause") {
    await setup.value?.cancelAndWait();
    await session.update({ paused: true }, signal);
  } else if (action === "resume") {
    await session.update({ paused: false }, signal);
  } else if (action === "recover") await recoverSetupQuestion(props.scope);
}
async function run(action: Parameters<typeof perform>[0]) {
  if (busy.value) return operation;
  if (
    (action === "open" && firstDay.snapshot.value?.record?.stage === "about") ||
    (action === "finish" && !state.record?.entered)
  )
    prepareSceneAudio("closing");
  const current = new AbortController();
  attempt = current;
  busy.value = true;
  error.value = undefined;
  if (action === "start") {
    startFailure.value = undefined;
    startFailureDismissed.value = false;
  }
  if (action === "access") accessCheck.value = "checking";
  operation = perform(action, current.signal)
    .catch((cause) => {
      if (alive && !current.signal.aborted) {
        if (action === "access" && accessCheck.value !== "success") {
          accessCheck.value = "failure";
          if (props.flow) error.value = cause;
        } else if (action === "start") startFailure.value = cause;
        else {
          if (
            props.flow === "firstDay" &&
            String(cause) === "onboarding.modelCheckFailed"
          ) {
            showAccess.value = true;
            returningToAccess.value = false;
            accessCheck.value = "failure";
          }
          error.value = cause;
        }
      }
    })
    .finally(() => {
      if (attempt === current) {
        attempt = undefined;
        operation = undefined;
        if (alive) busy.value = false;
      }
    });
  return operation;
}
function reopenAccess() {
  startFailureDismissed.value = true;
  error.value = undefined;
  accessCheck.value = "idle";
  showAccess.value = true;
}
async function cancelAccessCheck() {
  attempt?.abort();
  await operation;
  if (alive) accessCheck.value = "cancelled";
}
async function cancelAndWait() {
  attempt?.abort();
  await Promise.allSettled([
    setup.value?.cancelAndWait(),
    ...[conversationId.value]
      .filter((id): id is string => !!id)
      .map((id) => workspaceChat(props.scope, id).abortAndWait()),
  ]);
  await operation;
  await flush();
}
async function flush() {
  if (props.flow === "device") return;
  if (props.flow === "firstDay") await firstDay.flush();
  else await session.flush();
}
async function readTarget(target: ViewTarget) {
  if (target.kind !== "view" || target.viewId !== "files" || !target.contentId)
    return;
  const generation = ++readGeneration;
  try {
    const reply = await filesRequest(
      target.revision
        ? {
            workspaceId: props.scope,
            operation: "revision",
            path: target.contentId,
            revision: target.revision,
            exactPath: true,
          }
        : {
            workspaceId: props.scope,
            operation: "read",
            path: target.contentId,
          },
    );
    if (alive && generation === readGeneration) {
      if (reply.status !== "ok") throw new Error("references.unavailable");
      reader.value = reply.document;
    }
  } catch (cause) {
    if (alive && generation === readGeneration) error.value = cause;
  }
}
watch(
  () => chat.value?.state.questions,
  async () => {
    if (!alive) return;
    await session.retry().catch((cause) => {
      if (alive) error.value = cause;
    });
  },
  { deep: true },
);
watch(
  () => chat.value?.state.running,
  async (running, before) => {
    if (!running && before && alive) {
      await session.retry().catch((cause) => {
        if (alive) error.value = cause;
      });
      const next = await getStatus(props.scope).catch(() => null);
      if (alive && next) status.value = next;
    }
  },
);
onMounted(() =>
  initialize().catch((cause) => {
    if (alive) error.value = cause;
  }),
);
let stopCatalogListener: (() => void) | undefined;
onMounted(async () => {
  const stop = await listenInWindow<string>(
    "ai-models-changed",
    ({ payload }) => {
      if (
        (!payload || payload === props.scope) &&
        ready.value &&
        !busy.value &&
        !modelSaving.value
      )
        catalogUpdate = refreshSetupStatus();
    },
  ).catch(() => undefined);
  if (alive) stopCatalogListener = stop;
  else stop?.();
});
onBeforeUnmount(() => {
  stopCatalogListener?.();
  alive = false;
  readGeneration++;
  attempt?.abort();
  void flush()
    .catch(() => {})
    .finally(firstDay.dispose);
});
defineExpose({ cancelAndWait, flush });
</script>
<template>
  <SetupFrame
    v-if="!ready || (flow !== 'device' && (state.loading || !state.record))"
    :inert="inert || undefined"
    :step="flow === 'legacy' || flow === 'device' ? undefined : 1"
    :first-day="flow === 'firstDay'"
    :initial-from="initialFrom"
    :blocked="!!(error || state.error)"
  >
    <p v-if="error || state.error" role="status">
      {{ t("onboarding.loadFailed") }}
    </p>
    <SituateLoading
      v-else
      pending
      placement="inline"
      :label="t('navigation.openingWorkspaces')"
    />
    <p v-if="error || state.error" role="alert">
      {{ localizeError(error || state.error) }}
    </p>
    <SituateButton v-if="error || state.error" @click="run('retry')">{{
      t("onboarding.retry")
    }}</SituateButton>
    <template v-if="error || state.error">
      <SituateButton
        v-if="flow === 'device'"
        variant="secondary"
        @click="emit('device-done', scope)"
        >{{ t("onboarding.device.skip") }}</SituateButton
      >
      <SituateButton variant="secondary" @click="emit('workspaces')">{{
        t("errorRecovery.workspaces")
      }}</SituateButton>
      <ErrorActions
        boundary="onboarding"
        :error="error || state.error"
        :scope="scope"
      />
    </template>
  </SetupFrame>
  <WorkspaceCreationFrame
    v-else-if="editing"
    first-day
    :accent="previewAccent"
    :inert="inert"
  >
    <WorkspaceCreateForm
      :existing="editing"
      :busy="busy"
      :save="saveWorkspace"
      @accent="previewAccent = $event"
      @cancel="emit('workspaces')"
      @opened="returnToAccess"
    />
  </WorkspaceCreationFrame>
  <OnboardingView
    v-else
    :inert="inert || undefined"
    :state="state.record"
    :workspace-path="workspacePath"
    :workspace-name="workspaceName"
    :first-day-stage="firstDayStage"
    :device-setup="flow === 'device'"
    :initial-from="initialFrom"
    :busy="busy"
    :connected="connected"
    :access="access"
    :access-configured="!!status?.config && !changingConnection"
    :started="!!conversationId"
    :can-continue-support="canContinueSupport"
    :error="
      flow
        ? undefined
        : error ||
          state.error ||
          notice ||
          (chat?.state.questionActionPending ? chat.state.error : undefined)
    "
    @patch="session.patch"
    @action="run"
  >
    <template #first-day>
      <FirstDaySetup
        v-if="firstDayStage && firstDayStage !== 'access'"
        :stage="firstDayStage"
        :context="firstDay.context.value"
        :busy="busy || inert"
        @update:context="firstDay.patch"
        @next="run('next')"
        @skip="run('skip')"
        @back="run('back')"
        @open="run('open')"
        @create="emit('create-workspace')"
        @workspaces="emit('workspaces')"
      />
    </template>
    <template #start-recovery>
      <template v-if="startFailure">
        <SituateDialog
          :open="!startFailureDismissed"
          :aria-labelledby="`${startFailureId}-title`"
          :aria-describedby="`${startFailureId}-detail`"
          @cancel.prevent="startFailureDismissed = true"
        >
          <template #header>
            <h2 :id="`${startFailureId}-title`">
              {{ t("chat.actionFailed") }}
            </h2>
          </template>
          <p :id="`${startFailureId}-detail`" role="alert">
            {{ localizeError(startFailure) }}
          </p>
          <template #actions>
            <SituateButton variant="secondary" @click="reopenAccess">{{
              t("onboarding.access.change")
            }}</SituateButton>
            <SituateButton
              variant="secondary"
              autofocus
              @click="startFailureDismissed = true"
              >{{ t("settings.ai.dismiss") }}</SituateButton
            >
          </template>
        </SituateDialog>
        <SituateButton
          v-if="startFailureDismissed"
          variant="secondary"
          :disabled="busy"
          @click="reopenAccess"
          >{{ t("onboarding.access.change") }}</SituateButton
        >
      </template>
    </template>
    <template #access>
      <AiSetup
        v-if="!status?.config || changingConnection"
        ref="setup"
        class="setup-access"
        :scope="scope"
        :workspace-name="workspaceName"
        required
        embedded
        :device-setup="flow === 'device' && !changingConnection"
        @skip="emit('device-done', scope)"
        @back="backFromAccess"
        @connected="
          returningToAccess = false;
          status = $event;
          changingConnection = false;
        "
        @done="run('access')"
      />
      <template v-else>
        <div class="setup-model">
          <div class="model-heading">
            <span>{{ t("onboarding.access.modelLabel") }}</span>
            <SituateButton
              v-if="accessCheck === 'checking'"
              variant="secondary"
              size="small"
              @click="cancelAccessCheck"
              >{{ t("onboarding.access.cancel") }}</SituateButton
            >
            <SituateButton
              v-else
              variant="ghost"
              size="small"
              :disabled="busy"
              @click="
                changingConnection = true;
                accessCheck = 'idle';
              "
              >{{ t("onboarding.access.change") }}</SituateButton
            >
          </div>
          <ChatModelPicker
            appearance="field"
            :workspace-scope="scope"
            :label="t('onboarding.access.modelLabel')"
            :allow-inheritance="false"
            :status="status"
            :saving="modelSaving || busy"
            :running="busy"
            :unsaved="!!chat?.state.unsaved"
            :select-model="selectSetupModel"
            @catalog-refreshed="reconcileCatalog"
            @retry="refreshSetupStatus"
          />
        </div>
        <div :class="accessStatus ? 'setup-check-status' : 'sr-only'">
          <p
            v-if="!flow && accessStatus"
            class="setup-check-reserve"
            aria-hidden="true"
          >
            {{ t("onboarding.access.failure") }}
          </p>
          <p role="status" aria-live="polite" aria-atomic="true">
            {{ accessStatus }}
          </p>
        </div>
      </template>
    </template>
    <template #access-actions>
      <SituateButton
        v-if="flow === 'device'"
        variant="secondary"
        :disabled="busy || modelSaving"
        @click="emit('device-done', scope)"
        >{{ t("onboarding.device.skip") }}</SituateButton
      >
      <SituateButton
        v-if="flow === 'firstDay'"
        variant="ghost"
        :disabled="busy || modelSaving"
        @click="backFromAccess"
        >{{ t("onboarding.back") }}</SituateButton
      >
      <SituateButton
        :disabled="busy || modelSaving || !connected"
        @click="run(returningToAccess ? 'resume-access' : 'access')"
        >{{
          t(
            returningToAccess
              ? "onboarding.continue"
              : accessCheck === "failure" || accessCheck === "cancelled"
                ? "onboarding.access.retry"
                : "onboarding.access.check",
          )
        }}</SituateButton
      >
    </template>
    <template #notices>
      <div v-if="recoverable" class="setup-recovery">
        <SituateButton
          variant="ghost"
          size="small"
          :disabled="busy"
          @click="run('recover')"
          >{{ t("onboarding.conversation.recover") }}</SituateButton
        >
      </div>
      <div
        v-if="chat?.state.error && !chat.state.running"
        class="setup-recovery"
      >
        <SituateButton variant="ghost" size="small" @click="reopenAccess">{{
          t("onboarding.access.change")
        }}</SituateButton>
      </div>
    </template>
    <template #conversation>
      <ChatPane
        v-if="conversationId"
        :workspace-scope="scope"
        :conversation-id="conversationId"
        embedded
        fixed-chat-mode
        @navigate="readTarget"
      >
        <template #error-actions>
          <SituateButton variant="secondary" @click="reopenAccess">{{
            t("onboarding.access.change")
          }}</SituateButton>
        </template>
      </ChatPane>
    </template>
  </OnboardingView>
  <ErrorDialog
    v-if="flow && ready && (error || notice)"
    :open="true"
    :message="
      firstDay.contextConflict.value
        ? t('onboarding.firstDay.about.conflict')
        : error && access && accessCheck === 'failure'
          ? t('onboarding.access.failure')
          : localizeError(error || notice)
    "
    @dismiss="
      error = undefined;
      emit('dismiss-notice');
    "
  >
    <template v-if="firstDay.contextConflict.value" #actions>
      <SituateButton
        variant="secondary"
        :disabled="busy"
        @click="run('reload-context')"
      >
        {{ t("onboarding.firstDay.about.reload") }}
      </SituateButton>
    </template>
  </ErrorDialog>
  <SituateDialog
    :inert="inert || undefined"
    :open="!!reader"
    class="setup-reader"
    :aria-label="reader?.path"
    @close="closeReader"
    @cancel="closeReader"
  >
    <template v-if="reader">
      <h1 data-dialog-title data-localization-content="user">
        {{ reader.path }}
      </h1>
      <p>{{ t("files.readOnly") }}</p>
      <RenderedFile
        :session="workspaceSession(scope)"
        :path="reader.path"
        :text="reader.version.text"
        :document="reader"
        :editable="false"
        @navigate="
          readTarget({ kind: 'view', viewId: 'files', contentId: $event })
        "
      />
    </template>
    <template #actions
      ><SituateButton variant="secondary" @click="closeReader">{{
        t("onboarding.close")
      }}</SituateButton></template
    >
  </SituateDialog>
</template>
<style scoped>
.model-heading {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-2);
}
.setup-recovery {
  padding: var(--situate-space-1) var(--situate-space-4);
  flex: none;
}
.setup-reader {
  width: min(960px, calc(100vw - 32px));
  max-height: calc(100dvh - 32px);
}
.setup-model {
  display: grid;
  gap: var(--situate-space-2);
  min-width: 0;
}
.setup-model :deep(.model-picker),
.setup-model :deep(.situate-select),
.setup-model :deep(.manual-trigger) {
  width: 100%;
  max-width: none;
}
.setup-check-status {
  min-height: 3.2em;
  padding: var(--situate-space-3) var(--situate-space-4);
  border-radius: var(--situate-radius-control);
  background: var(--situate-accent-soft, var(--situate-lilac));
  display: grid;
  align-items: center;
}
.setup-check-status p {
  grid-area: 1 / 1;
  margin: 0;
}
.setup-check-reserve {
  visibility: hidden;
}
@media (max-width: 700px) {
  .setup-check-status {
    padding: var(--situate-space-2) 0;
  }
  .setup-check-reserve {
    display: none;
  }
}
</style>
