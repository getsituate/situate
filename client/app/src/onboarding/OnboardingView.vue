<script setup lang="ts">
import "@situate/localization/onboarding";
import { computed, useId, useTemplateRef, watch } from "vue";
import { localizeError, t } from "@situate/localization";
import {
  SituateButton,
  SituateCheckbox,
  SituateRadio,
  SituateTextarea,
} from "@situate/ui";
import SetupFrame from "./SetupFrame.vue";
import SetupTask from "./SetupTask.vue";
import type { OnboardingRecord } from "./types";

const props = defineProps<{
  state: OnboardingRecord | null;
  deviceSetup?: boolean;
  workspacePath: string;
  workspaceName?: string;
  initialFrom?: number;
  finaleTime?: number;
  firstDayStage?: "access" | "overview" | "plugins" | "about" | "legacy";
  busy: boolean;
  connected: boolean;
  access: boolean;
  accessConfigured: boolean;
  started: boolean;
  canContinueSupport?: boolean;
  error?: unknown;
}>();
const emit = defineEmits<{
  patch: [patch: Partial<OnboardingRecord>];
  action: [
    action: "start" | "finish" | "support" | "pause" | "resume" | "retry",
  ];
}>();
const id = useId();
const modelHeading = useTemplateRef<HTMLElement>("modelHeading");
watch(modelHeading, (heading) => {
  if ((!props.firstDayStage && !props.deviceSetup) || !heading) return;
  const frame = heading.closest(".setup-frame");
  if (frame) frame.scrollTop = 0;
  heading.focus({ preventScroll: true });
});
const intentLabels = computed(() => ({
  keep: t("onboarding.conversation.keep"),
  change: t("onboarding.conversation.change"),
  help: t("onboarding.conversation.help"),
}));
const conversation = computed(
  () =>
    !props.firstDayStage &&
    props.started &&
    !props.access &&
    !props.state?.paused,
);
const step = computed(() => {
  if (props.firstDayStage === "legacy") return undefined;
  if (props.access) return 1;
  if (props.firstDayStage) return props.firstDayStage === "about" ? 3 : 2;
  if (!props.state) return undefined;
  if (["sources", "review"].includes(props.state.step)) return 3;
  return ["support", "complete"].includes(props.state.step) ? 4 : 2;
});
function input(event: Event) {
  return (event.target as HTMLTextAreaElement).value;
}
</script>
<template>
  <SetupFrame
    continuous
    class="conversation-setup"
    :class="{ 'with-conversation': conversation }"
    :conversation="conversation"
    :first-day="!!firstDayStage || deviceSetup"
    :hide-progress="deviceSetup"
    :workspace="workspaceName ?? workspacePath"
    :step="step"
    :initial-from="initialFrom"
    :finale-time="finaleTime"
    :paused="!deviceSetup && !firstDayStage && state?.paused"
    :blocked="!!error"
    :labelledby="
      conversation ||
      (firstDayStage && !access) ||
      (access && !accessConfigured)
        ? undefined
        : id
    "
  >
    <template #finale-actions><slot name="finale-actions" /></template>
    <template #actions>
      <div
        v-if="!deviceSetup && !firstDayStage && state?.instructionRevision"
        class="conversation-actions"
      >
        <SituateButton
          v-if="
            started &&
            !access &&
            !state.paused &&
            !state.entered &&
            ['sources', 'review'].includes(state.step)
          "
          :disabled="busy || !canContinueSupport"
          @click="emit('action', 'support')"
          >{{ t("onboardingAgent.choice.support") }}</SituateButton
        >
        <SituateButton
          v-if="['sources', 'review', 'support'].includes(state.step)"
          :variant="state.step === 'support' ? 'primary' : 'secondary'"
          :disabled="busy || (!state.entered && !connected)"
          @click="emit('action', 'finish')"
          >{{ t("onboardingAgent.choice.finish") }}</SituateButton
        >
      </div>
    </template>
    <slot v-if="firstDayStage && !access" name="first-day" />
    <div
      v-else-if="!deviceSetup && !firstDayStage && state?.paused"
      class="setup-message"
    >
      <h1 :id="id">{{ t("onboarding.paused.title") }}</h1>
      <p>{{ t("onboarding.paused.detail") }}</p>
      <SituateButton :disabled="busy" @click="emit('action', 'resume')">{{
        t("onboarding.resume")
      }}</SituateButton>
    </div>
    <div v-else-if="access" class="setup-access-panel">
      <p v-if="error" role="alert">{{ localizeError(error) }}</p>
      <SituateButton
        v-if="error"
        variant="secondary"
        :disabled="busy"
        @click="emit('action', 'retry')"
        >{{ t("onboarding.retry") }}</SituateButton
      >
      <SetupTask v-if="accessConfigured">
        <h1 :id="id" ref="modelHeading" tabindex="-1">
          {{ t("onboarding.access.modelTitle") }}
        </h1>
        <p>
          {{
            deviceSetup
              ? t("onboarding.device.modelDetail")
              : t("onboarding.access.modelDetail")
          }}
        </p>
        <slot name="access" />
        <template #actions><slot name="access-actions" /></template>
      </SetupTask>
      <slot v-else name="access" />
    </div>
    <form
      v-else-if="state && !started"
      class="starting-details"
      @submit.prevent="emit('action', 'start')"
    >
      <header class="method-introduction">
        <h1 :id="id">{{ t("onboarding.conversation.briefTitle") }}</h1>
        <p>{{ t("onboarding.conversation.briefHelp") }}</p>
      </header>
      <section class="conversation-explanation" :aria-labelledby="`${id}-chat`">
        <h2 :id="`${id}-chat`">{{ t("onboarding.conversation.chatTitle") }}</h2>
        <p>{{ t("onboarding.conversation.chatHelp") }}</p>
      </section>
      <p v-if="error" role="alert">{{ localizeError(error) }}</p>
      <SituateButton
        v-if="error"
        variant="secondary"
        :disabled="busy"
        @click="emit('action', 'retry')"
        >{{ t("onboarding.retry") }}</SituateButton
      >
      <slot name="start-recovery" />
      <div class="source-details">
        <p :id="`${id}-source-help`">
          {{ t("onboarding.conversation.sourceHelp") }}
        </p>
        <label v-if="!state.fresh" :for="`${id}-sources`"
          >{{ t("onboarding.conversation.sources") }}
          <SituateTextarea
            :id="`${id}-sources`"
            :value="state.sourceDescription"
            :aria-describedby="`${id}-source-help`"
            :placeholder="t('onboarding.conversation.sourcesPlaceholder')"
            rows="2"
            required
            :disabled="busy"
            @input="emit('patch', { sourceDescription: input($event) })"
          />
        </label>
        <label class="fresh-choice" :for="`${id}-fresh`"
          ><SituateCheckbox
            :id="`${id}-fresh`"
            :checked="!!state.fresh"
            :disabled="busy"
            @change="
              emit('patch', {
                fresh: ($event.target as HTMLInputElement).checked,
              })
            "
          />{{ t("onboarding.conversation.fresh") }}</label
        >
      </div>
      <div class="method-preferences">
        <fieldset :disabled="busy">
          <legend>{{ t("onboarding.conversation.intent") }}</legend>
          <label
            v-for="intent in ['keep', 'change', 'help'] as const"
            :key="intent"
            :for="`${id}-intent-${intent}`"
            class="intent-choice"
            :class="{ selected: (state.intent ?? 'help') === intent }"
          >
            <SituateRadio
              :id="`${id}-intent-${intent}`"
              :name="`${id}-intent`"
              :value="intent"
              :checked="(state.intent ?? 'help') === intent"
              @change="emit('patch', { intent })"
            />{{ intentLabels[intent] }}
          </label>
        </fieldset>
        <label :for="`${id}-preferences`"
          >{{ t("onboarding.conversation.preferences") }}
          <SituateTextarea
            :id="`${id}-preferences`"
            :value="state.description"
            :aria-describedby="`${id}-hint`"
            rows="2"
            :disabled="busy"
            @input="emit('patch', { description: input($event) })"
          />
        </label>
        <span :id="`${id}-hint`" class="hint">{{
          t("onboarding.conversation.preferencesHint")
        }}</span>
      </div>
      <div class="setup-next">
        <p>{{ t("onboarding.conversation.laterHelp") }}</p>
        <SituateButton
          type="submit"
          :disabled="
            busy ||
            !connected ||
            (!state.fresh && !state.sourceDescription.trim())
          "
          >{{ t("onboarding.conversation.start") }}</SituateButton
        >
      </div>
    </form>
    <div v-else class="guided-conversation">
      <div v-if="error" class="setup-error" role="alert">
        <p>{{ localizeError(error) }}</p>
        <SituateButton
          variant="secondary"
          size="small"
          :disabled="busy"
          @click="emit('action', 'retry')"
          >{{ t("onboarding.retry") }}</SituateButton
        >
      </div>
      <slot name="notices" />
      <slot name="conversation" />
    </div>
  </SetupFrame>
</template>
<style scoped>
.setup-access-panel {
  display: flex;
  flex-direction: column;
  min-height: 0;
  gap: var(--situate-space-4);
}
.conversation-actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: var(--situate-space-3);
}
.starting-details,
.setup-message {
  display: grid;
  gap: var(--situate-space-5);
  min-width: 0;
}
.starting-details {
  gap: var(--situate-space-7);
}
.method-introduction,
.conversation-explanation,
.source-details,
.method-preferences,
.setup-next {
  display: grid;
  gap: var(--situate-space-3);
  min-width: 0;
}
.method-introduction p {
  max-width: 55ch;
  font-size: var(--situate-text-body);
}
.conversation-explanation {
  padding: var(--situate-space-4) var(--situate-space-4-5);
  border-radius: var(--situate-radius-control);
  background: var(--situate-accent-soft, var(--situate-paper));
  gap: var(--situate-space-1-5);
}
.conversation-explanation h2 {
  margin: 0;
  font-size: var(--situate-text-control);
  line-height: var(--situate-leading-compact);
}
.method-preferences {
  gap: var(--situate-space-4);
}
.setup-next {
  border-top: 1px solid var(--situate-line);
  padding-top: var(--situate-space-5);
  gap: var(--situate-space-4);
}
.starting-details p,
.starting-details h1,
.starting-details h2 {
  overflow-wrap: anywhere;
}
h1 {
  font-size: clamp(24px, 2.8vw, 36px);
  line-height: 1.15;
  letter-spacing: -0.035em;
  margin: 0;
}
h1[tabindex="-1"]:focus {
  outline: none;
}
p {
  font-size: var(--situate-text-small);
  line-height: 1.6;
  margin: 0;
}
.starting-details label {
  display: grid;
  gap: var(--situate-space-2);
  font-size: var(--situate-text-small);
  font-weight: 600;
}
.starting-details .fresh-choice {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2-5);
  font-weight: 400;
}
fieldset {
  border: 0;
  padding: 0;
  margin: 0;
  min-width: 0;
  display: grid;
  gap: var(--situate-space-2);
}
legend {
  font-size: var(--situate-text-small);
  font-weight: 600;
  margin-bottom: var(--situate-space-2-5);
}
.starting-details .intent-choice {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2-5);
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  padding: var(--situate-space-3);
  min-height: 48px;
  font-weight: 400;
}
.intent-choice.selected {
  border-color: var(--situate-accent-strong, var(--situate-violet-deep));
  background: var(--situate-accent-soft, var(--situate-paper));
}
.hint {
  color: var(--situate-muted);
  font-size: var(--situate-text-label);
  line-height: 1.5;
}
.with-conversation {
  display: flex;
  flex-direction: column;
  overflow: auto;
}
.with-conversation :deep(.frame-header),
.with-conversation :deep(.setup-steps) {
  flex: none;
}
.with-conversation :deep(.frame-stage) {
  width: 100%;
  flex: 1;
  min-height: 0;
  align-items: stretch;
}
.with-conversation :deep(.setup-panel) {
  width: 100%;
  height: 100%;
  padding: 0;
  overflow: hidden;
}
.guided-conversation {
  height: 100%;
  display: flex;
  flex-direction: column;
  min-height: 0;
}
.guided-conversation :deep(.chat-pane) {
  flex: 1;
  min-height: 0;
  width: 100%;
}
@media (max-width: 1000px) {
  .with-conversation :deep(.frame-stage) {
    grid-template-columns: minmax(0, 1fr);
  }
  .with-conversation :deep(.frame-art) {
    display: none;
  }
}
.setup-error {
  padding: var(--situate-space-3) var(--situate-space-5);
  flex: none;
}
.setup-error p {
  margin-bottom: var(--situate-space-2);
}
</style>
