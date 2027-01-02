<script setup lang="ts">
import {
  computed,
  nextTick,
  onErrorCaptured,
  provide,
  ref,
  shallowRef,
  useTemplateRef,
  watch,
} from "vue";
import { t, localizeError } from "@situate/localization";
import {
  SituateButton,
  SituateIcon,
  SituateIconButton,
  SituateLoading,
  type ShortcutHint,
} from "@situate/ui";
import {
  currentEntry,
  type PresentationValue,
  type ViewTarget,
} from "./navigation";
import type { Pane, TopicTab } from "./model";
import { openInNewTabKey } from "./tab-navigation";
import { decodeTarget } from "./storage";
import type { WorkspaceUi } from "./runtime";
import { resolveViewTarget, viewType } from "./registry";
import { reportFailure } from "../diagnostics/failures";
import { recoveryMode, pluginMayExecute } from "../recovery";
import { isIosProviderWorkspace } from "../workspaces/api";
import type ChatPane from "../components/ChatPane.vue";
import type { ActionIssue } from "../ai/chat-recovery";
import { guideNavigationKey } from "../user-guide/guide";

const props = defineProps<{
  ui: WorkspaceUi;
  pane: Pane;
  tab: TopicTab;
  workspaceName: string;
  workspaceRoot?: string;
  focusConversation?: string;
  dictationShortcut?: ShortcutHint;
}>();
const emit = defineEmits<{
  newConversation: [];
  investigate: [
    issue: ActionIssue,
    workKey: string,
    split: boolean,
    ticket: typeof ticket,
    conversationId: string,
  ];
  openInNewTab: [
    target: ViewTarget,
    presentation: PresentationValue | undefined,
    isCurrent: () => boolean,
  ];
  composerFocused: [id: string];
  reference: [value: unknown];
  identity: [value: unknown];
  error: [value: unknown];
}>();
const ticket = props.ui.session.capture({
  tabId: props.tab.id,
  paneId: props.pane.id,
});
const entry = computed(() => currentEntry(props.pane.navigation));
provide(openInNewTabKey, (target, presentation) => {
  const entryId = entry.value.id;
  try {
    emit(
      "openInNewTab",
      decodeTarget(target),
      presentation,
      () => props.ui.session.current(ticket) && entry.value.id === entryId,
    );
  } catch (error) {
    emit("error", error);
  }
});
const plugins = shallowRef<Awaited<WorkspaceUi["plugins"]>>();
const availability = computed(() =>
  resolveViewTarget(
    entry.value.target,
    props.ui.registry,
    plugins.value?.state.plugins,
  ),
);
const openingLabel = computed(() =>
  t(
    entry.value.target.kind === "conversation"
      ? "layoutHost.openingConversation"
      : "layoutHost.openingView",
  ),
);
const definition = computed(() =>
  props.ui.registry.definitions.get(viewType(entry.value.target)),
);
void props.ui.plugins
  ?.then((runtime) => {
    plugins.value = runtime;
  })
  .catch(() => undefined);
const suspendedPlugin = computed(() => {
  const target = entry.value.target;
  if (definition.value || target.kind !== "view" || recoveryMode() !== true)
    return;
  const id = target.viewId.split(":")[0]!;
  return target.viewId.includes(":") &&
    plugins.value?.state.plugins.some(
      (plugin) => plugin.id === id && plugin.enabled,
    ) &&
    !pluginMayExecute(props.ui.session.workspaceId, id)
    ? id
    : undefined;
});
const resuming = ref(false);
async function resume() {
  if (!suspendedPlugin.value || resuming.value) return;
  resuming.value = true;
  try {
    await (await props.ui.plugins)?.resume(suspendedPlugin.value);
  } catch (error) {
    emit("error", error);
  } finally {
    resuming.value = false;
  }
}
const failed = ref(false);
const retry = ref(0);
const conversationView =
  useTemplateRef<InstanceType<typeof ChatPane>>("conversationView");
const canDictate = computed(
  () => !opening.value && !failed.value && !!conversationView.value?.canDictate,
);
defineExpose({
  canDictate,
  dictate: () => (canDictate.value ? conversationView.value?.dictate() : false),
});
const awaitingView = ref(false);
const awaitingConversation = ref(false);
const opening = computed(
  () =>
    !failed.value &&
    (availability.value.status === "loading" ||
      awaitingView.value ||
      awaitingConversation.value),
);
const showAll = ref(false);
const chooser = ref<HTMLElement>();
async function browseAll(all: boolean) {
  showAll.value = all;
  await nextTick();
  chooser.value
    ?.querySelector<HTMLElement>(all ? ".chooser-back" : ".all-views")
    ?.focus({ preventScroll: true });
}
const available = computed(() => props.ui.registry.browsableViews);
const pins = computed(() => props.ui.session.state.document?.pinnedViews ?? []);
const choices = computed(() =>
  showAll.value
    ? available.value
    : pins.value.flatMap((id) =>
        available.value.filter((view) => view.id === id),
      ),
);
watch(
  () => entry.value.id,
  () => {
    failed.value = false;
    awaitingView.value = false;
    awaitingConversation.value = false;
    showAll.value = false;
  },
);
onErrorCaptured((error) => {
  reportFailure("view", error, props.ui.session.workspaceId);
  failed.value = true;
  return false;
});
function retain(entryId: string, value: PresentationValue) {
  if (!props.ui.session.current(ticket)) return;
  props.ui.session.dispatch({
    type: "retain-presentation",
    tabId: props.tab.id,
    paneId: props.pane.id,
    entryId,
    presentation: value,
  });
}
function investigate(issue: ActionIssue, workKey: string, split: boolean) {
  const target = entry.value.target;
  if (target.kind === "conversation")
    emit("investigate", issue, workKey, split, ticket, target.conversationId);
}
async function open(target: ViewTarget, presentation?: PresentationValue) {
  try {
    return await props.ui.coordinator.open(
      target,
      ticket,
      undefined,
      presentation,
    );
  } catch (error) {
    emit("error", error);
    return false;
  }
}
provide(
  guideNavigationKey,
  shallowRef((target) => open(target)),
);
const viewProps = computed(() => {
  const target = entry.value.target;
  const entryId = entry.value.id;
  const common = {
    workspaceId: props.ui.session.workspaceId,
    workspaceName: props.workspaceName,
    embedded: true,
    presentation: entry.value.presentation,
    onPresentation: (value: PresentationValue) => retain(entryId, value),
  };
  if (target.kind === "conversation" || target.kind === "new-conversation")
    return {
      ...common,
      workspaceScope: props.ui.session.workspaceId,
      openingInHost: true,
      onOpening: (pending: boolean) => {
        if (entry.value.id === entryId) awaitingConversation.value = pending;
      },
      conversationId: target.conversationId,
      dictationShortcut: props.dictationShortcut,
      focusComposerOnOpen: props.focusConversation === target.conversationId,
      onComposerFocused: () => emit("composerFocused", target.conversationId),
      navigationId: "",
      navigationOpen: false,
    };
  if (target.kind === "view")
    return {
      ...common,
      ...(target.viewId === "files"
        ? { workspaceRoot: props.workspaceRoot }
        : {}),
      target: { contentId: target.contentId, revision: target.revision },
    };
  return common;
});
</script>

<template>
  <SituateLoading
    v-if="opening"
    :key="entry.id"
    class="view-opening"
    pending
    :label="openingLabel"
  />
  <section
    v-if="entry.target.kind === 'empty' || availability.status === 'missing'"
    ref="chooser"
    class="view-chooser"
    :aria-label="t('layoutHost.chooseView')"
  >
    <div class="chooser-content">
      <SituateButton
        variant="plain"
        v-if="showAll"
        type="button"
        class="chooser-back"
        @click="browseAll(false)"
      >
        <SituateIcon name="back" />{{ t("layoutHost.back") }}
      </SituateButton>
      <h2>
        {{ showAll ? t("layoutHost.allViews") : t("layoutHost.chooserTitle") }}
      </h2>
      <SituateButton
        variant="plain"
        v-if="!showAll && !isIosProviderWorkspace(ui.session.workspaceId)"
        class="new-conversation"
        type="button"
        @click="emit('newConversation')"
      >
        <SituateIcon name="chat" /><span>{{ t("navigation.newChat") }}</span
        ><SituateIcon name="plus" />
      </SituateButton>
      <section
        :aria-label="
          showAll ? t('layoutHost.allViews') : t('layoutHost.pinnedViews')
        "
      >
        <h3 v-if="!showAll">{{ t("layoutHost.pinnedViews") }}</h3>
        <div class="view-choices">
          <div v-for="view in choices" :key="view.id" class="view-choice">
            <SituateButton
              variant="plain"
              class="choose-view"
              type="button"
              @click="open({ kind: 'view', viewId: view.id })"
            >
              <SituateIcon :name="view.icon" /><span
                data-localization-content="user"
                >{{ view.title() }}</span
              ><SituateIcon name="forward" />
            </SituateButton>
            <SituateIconButton
              v-if="showAll"
              icon="pin"
              :label="
                pins.includes(view.id)
                  ? t('layoutHost.unpin', { title: view.title() })
                  : t('layoutHost.pin', { title: view.title() })
              "
              :aria-pressed="pins.includes(view.id)"
              @click="ui.session.pin(view.id)"
            />
          </div>
        </div>
        <template v-if="!showAll && !choices.length">
          <p>{{ t("layoutHost.noPinnedViews") }}</p>
          <p class="chooser-help">{{ t("layoutHost.noPinnedHelp") }}</p>
        </template>
      </section>
      <SituateButton
        variant="plain"
        v-if="!showAll"
        type="button"
        class="all-views"
        @click="browseAll(true)"
      >
        {{ t("layoutHost.allViews") }}<SituateIcon name="forward" />
      </SituateButton>
    </div>
  </section>
  <template v-else-if="availability.status === 'loading'"></template>
  <section
    v-else-if="availability.status === 'error'"
    class="view-message"
    role="status"
  >
    <p>{{ localizeError(availability.error) }}</p>
    <SituateButton
      v-if="availability.retry"
      variant="secondary"
      @click="availability.status === 'error' && availability.retry?.()"
      >{{ t("layoutHost.retry") }}</SituateButton
    >
  </section>
  <section v-else-if="suspendedPlugin" class="view-message" role="status">
    <h2>{{ t("recovery.pausedView") }}</h2>
    <p>{{ t("recovery.risk") }}</p>
    <SituateButton :disabled="resuming" @click="resume">{{
      t("recovery.resume")
    }}</SituateButton>
    <SituateButton
      variant="secondary"
      @click="open({ kind: 'view', viewId: 'plugins' })"
      >{{ t("recovery.manage") }}</SituateButton
    >
    <SituateButton
      variant="ghost"
      @click="
        open({ kind: 'view', viewId: 'plugins', contentId: suspendedPlugin })
      "
      >{{ t("pluginManagement.inspect") }}</SituateButton
    >
  </section>
  <section
    v-else-if="!definition || failed || availability.status === 'unavailable'"
    class="view-message"
    role="status"
  >
    <h2>
      {{
        failed ? t("layoutHost.viewFailed") : t("layoutHost.viewUnavailable")
      }}
    </h2>
    <p>{{ t("layoutHost.viewUnavailableHelp") }}</p>
    <SituateButton
      variant="plain"
      v-if="definition"
      type="button"
      @click="
        failed = false;
        retry++;
      "
    >
      {{ t("layoutHost.retry") }}
    </SituateButton>
    <SituateButton
      variant="secondary"
      type="button"
      @click="open({ kind: 'empty' })"
    >
      {{ t("layoutHost.chooseView") }}
    </SituateButton>
  </section>
  <Suspense
    v-else
    :key="definition.id === 'settings' ? retry : `${entry.id}:${retry}`"
    @pending="awaitingView = true"
    @resolve="awaitingView = false"
  >
    <slot
      v-if="
        definition.id === 'settings' ||
        definition.id === 'plugins' ||
        definition.id === 'documents'
      "
      :name="definition.id"
      :component="definition.component"
      :entry="entry"
      :ticket="ticket"
      :retain="viewProps.onPresentation"
    />
    <component
      v-else
      :is="definition.component"
      :ref="definition.id === 'conversation' ? 'conversationView' : undefined"
      v-bind="viewProps"
      @navigate="open"
      @investigate="investigate"
      @leave="open({ kind: 'empty' })"
      @reference="emit('reference', $event)"
      @identity="emit('identity', $event)"
    />
  </Suspense>
</template>

<style scoped>
.view-opening {
  position: absolute;
  inset: 0;
  pointer-events: none;
}
.view-chooser {
  height: 100%;
  overflow: auto;
  overscroll-behavior: contain;
  display: flex;
  padding: var(--situate-space-8) var(--situate-space-6);
}
.chooser-content {
  width: min(440px, 100%);
  margin: auto;
}
.chooser-content h2 {
  margin: 0 0 var(--situate-space-6);
  font-size: var(--situate-text-heading);
  line-height: 1.25;
  letter-spacing: var(--situate-tracking-heading);
}
.chooser-content h3 {
  margin: 0 0 var(--situate-space-2);
  font-size: var(--situate-text-caption);
  font-weight: 500;
  color: var(--situate-muted);
}
.new-conversation {
  display: flex;
  align-items: center;
  width: 100%;
  min-height: 56px;
  gap: var(--situate-space-3);
  padding: var(--situate-space-3) var(--situate-space-4);
  margin-bottom: var(--situate-space-8);
  border: 1px solid var(--situate-control-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-surface);
  color: var(--situate-accent-strong, var(--situate-violet-deep));
  text-align: start;
  font-weight: 600;
}
.new-conversation span {
  flex: 1;
}
.view-choice {
  display: flex;
  align-items: center;
  gap: var(--situate-space-1);
}
.choose-view {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
  min-width: 0;
  flex: 1;
  min-height: 52px;
  padding: var(--situate-space-3);
  border: 0;
  border-radius: var(--situate-radius-inset);
  background: transparent;
  text-align: start;
}
.choose-view span {
  flex: 1;
}
.choose-view svg {
  flex-shrink: 0;
  color: var(--situate-muted);
}
.chooser-content button {
  font-size: var(--situate-text-small);
}
.chooser-content button:hover {
  background: var(--situate-accent-soft, var(--situate-lilac));
}
.all-views,
.chooser-back {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
  min-height: 44px;
  border: 0;
  padding: var(--situate-space-2) var(--situate-space-3);
  border-radius: var(--situate-radius-inset);
  background: transparent;
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.all-views {
  margin-top: var(--situate-space-4);
}
.chooser-back {
  margin-bottom: var(--situate-space-4);
}
.chooser-content p {
  font-size: var(--situate-text-small);
  margin: var(--situate-space-2) 0;
}
.chooser-help {
  color: var(--situate-muted);
}
@container pane (max-width: 360px) {
  .view-chooser {
    padding: var(--situate-space-6) var(--situate-space-5);
  }
  .chooser-content h2 {
    font-size: 21px;
  }
}

.view-message {
  margin: auto;
  padding: var(--situate-space-6);
  max-width: 480px;
}
.view-message button {
  margin: var(--situate-space-2);
  min-height: 44px;
}
</style>
