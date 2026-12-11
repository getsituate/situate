<script setup lang="ts">
import "@situate/localization/onboarding";
import { t } from "@situate/localization";
import { SituateButton, SituateIcon, SituateTextarea } from "@situate/ui";
import { computed, onMounted, ref, useId, watch } from "vue";

const props = defineProps<{
  stage: "overview" | "plugins" | "about" | "legacy";
  context: string;
  busy?: boolean;
}>();
const emit = defineEmits<{
  next: [];
  back: [];
  open: [];
  create: [];
  workspaces: [];
  "update:context": [context: string];
}>();

const id = useId();
const heading = ref<HTMLElement>();
function focusHeading() {
  const panel = heading.value?.closest(".setup-panel");
  if (panel) panel.scrollTop = 0;
  const content = heading.value?.closest(".explanation-content");
  if (content) content.scrollTop = 0;
  const frame = panel?.closest(".setup-frame");
  if (frame) frame.scrollTop = 0;
  heading.value?.focus({ preventScroll: true });
}
onMounted(focusHeading);
watch(() => props.stage, focusHeading, { flush: "post" });

const examples = computed(() => ({
  request: t("onboarding.firstDay.request.label"),
  draft: t("onboarding.firstDay.draft.label"),
}));
const selected = ref<"request" | "draft">("draft");
</script>

<template>
  <section
    v-if="stage === 'overview' || stage === 'plugins'"
    class="explanation"
    :aria-labelledby="`${id}-heading`"
  >
    <div class="explanation-content">
      <div class="introduction">
        <h1 :id="`${id}-heading`" ref="heading" tabindex="-1">
          {{
            stage === "overview"
              ? t("onboarding.firstDay.overview.heading")
              : t("onboarding.firstDay.plugins.heading")
          }}
        </h1>
        <p>
          {{
            stage === "overview"
              ? t("onboarding.firstDay.overview.intro")
              : t("onboarding.firstDay.plugins.intro")
          }}
        </p>
      </div>
      <section class="example" :aria-labelledby="`${id}-example`">
        <div class="example-bar">
          <h2 :id="`${id}-example`">
            {{
              stage === "overview"
                ? t("onboarding.firstDay.overview.example")
                : t("onboarding.firstDay.plugins.example")
            }}
          </h2>
          <div
            v-if="stage === 'overview'"
            class="frame-choices"
            role="group"
            :aria-label="t('onboarding.firstDay.overview.messages')"
          >
            <SituateButton
              v-for="(label, key) in examples"
              :key="key"
              variant="ghost"
              size="small"
              :aria-pressed="key === selected"
              :aria-controls="`${id}-message`"
              @click="selected = key"
              >{{ label }}</SituateButton
            >
          </div>
        </div>
        <div
          :id="`${id}-message`"
          class="example-thread"
          :aria-live="stage === 'overview' ? 'polite' : undefined"
        >
          <p
            v-if="stage === 'plugins' || selected === 'request'"
            class="example-request"
          >
            {{
              stage === "plugins"
                ? t("onboarding.firstDay.plugins.request")
                : t("onboarding.firstDay.request.message")
            }}
          </p>
          <p v-if="stage === 'plugins'" class="example-reply">
            {{ t("onboarding.firstDay.plugins.reply") }}
          </p>
          <template v-else-if="selected === 'draft'">
            <p class="example-reply">
              {{ t("onboarding.firstDay.draft.message") }}
            </p>
            <ul class="example-sources" role="list">
              <li>
                <SituateIcon name="notes" />
                {{ t("onboarding.firstDay.draft.note") }}
              </li>
              <li>
                <SituateIcon name="check" />
                {{ t("onboarding.firstDay.draft.task") }}
              </li>
            </ul>
          </template>
        </div>
        <p
          v-if="stage === 'overview' && selected === 'draft'"
          class="example-caption"
        >
          {{ t("onboarding.firstDay.draft.caption") }}
        </p>
      </section>
    </div>
    <div class="actions next setup-bottom-actions">
      <SituateButton
        v-if="stage === 'plugins'"
        variant="ghost"
        :disabled="busy"
        @click="emit('back')"
        >{{ t("onboarding.back") }}</SituateButton
      >
      <SituateButton :busy="busy" @click="emit('next')"
        >{{ t("onboarding.continue") }} <SituateIcon name="forward"
      /></SituateButton>
    </div>
  </section>
  <form
    v-else-if="stage === 'about'"
    class="compact about"
    :aria-labelledby="`${id}-heading`"
    @submit.prevent="!busy && emit('open')"
  >
    <h1 :id="`${id}-heading`" ref="heading" tabindex="-1">
      {{ t("onboarding.firstDay.about.heading") }}
    </h1>
    <div class="context-field">
      <label :for="`${id}-context`">{{
        t("onboarding.firstDay.about.label")
      }}</label>
      <p :id="`${id}-context-help`">
        {{ t("onboarding.firstDay.about.help") }}
      </p>
      <SituateTextarea
        :id="`${id}-context`"
        :model-value="context"
        :placeholder="t('onboarding.firstDay.about.placeholder')"
        :aria-describedby="`${id}-context-help`"
        :readonly="busy"
        rows="5"
        @update:model-value="emit('update:context', String($event))"
      />
    </div>
    <div class="actions setup-bottom-actions">
      <SituateButton variant="ghost" :disabled="busy" @click="emit('back')">{{
        t("onboarding.back")
      }}</SituateButton>
      <SituateButton type="submit" :busy="busy"
        >{{ t("navigation.openWorkspaceDetail") }} <SituateIcon name="forward"
      /></SituateButton>
    </div>
  </form>
  <section v-else class="compact legacy" :aria-labelledby="`${id}-heading`">
    <h1 :id="`${id}-heading`" ref="heading" tabindex="-1">
      {{ t("onboarding.firstDay.legacy.heading") }}
    </h1>
    <p>{{ t("onboarding.firstDay.legacy.detail") }}</p>
    <div class="actions">
      <SituateButton
        variant="ghost"
        :disabled="busy"
        @click="emit('workspaces')"
        >{{ t("onboarding.firstDay.legacy.workspaces") }}</SituateButton
      >
      <SituateButton :busy="busy" @click="emit('create')">{{
        t("onboarding.firstDay.legacy.create")
      }}</SituateButton>
    </div>
  </section>
</template>

<style scoped>
.explanation,
.explanation-content {
  display: grid;
  min-inline-size: 0;
  min-block-size: 0;
}
.explanation {
  grid-template-rows: minmax(0, 1fr) auto;
  gap: var(--situate-space-5);
}
.explanation-content {
  align-content: start;
  gap: inherit;
  overflow: var(--setup-example-overflow, auto);
}
h1 {
  margin: 0;
  font: 600 clamp(1.6rem, 3vw, 2.4rem) / 1.12 var(--situate-font-display);
  letter-spacing: var(--situate-tracking-heading);
  text-wrap: balance;
  overflow-wrap: anywhere;
}
h1:focus {
  outline: none;
}
.introduction p {
  margin: var(--situate-space-4) 0 0;
  max-width: 60ch;
  font-size: var(--situate-text-body);
  line-height: var(--situate-leading-body);
}
.example {
  display: grid;
  gap: var(--situate-space-2-5);
  margin: 0;
  min-width: 0;
}
.example-bar h2 {
  margin: 0;
  font: inherit;
  text-wrap: balance;
}
.example-bar,
.frame-choices {
  display: flex;
  flex-wrap: wrap;
}
.example-bar {
  min-height: var(--situate-target-min);
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-1) var(--situate-space-3);
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
}
.frame-choices {
  gap: var(--situate-space-0-5);
}
.frame-choices button[aria-pressed="true"] {
  background: var(--situate-lilac);
  color: var(--situate-violet-deep);
}
.example-thread {
  display: grid;
  gap: var(--situate-space-4);
  padding: clamp(14px, 3vw, 26px);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-note);
  background: var(--setup-example-surface, var(--situate-paper));
  font-size: var(--situate-text-body);
  overflow-wrap: anywhere;
}
.example-request,
.example-reply,
.example-caption,
.example-sources {
  margin: 0;
}
.example-request {
  justify-self: end;
  max-width: 90%;
  padding: var(--situate-space-3);
  border-radius: var(--situate-radius-control);
  background: var(--situate-lilac);
}
.example-sources {
  list-style: none;
  display: grid;
  gap: var(--situate-space-2);
  padding: var(--situate-space-3) 0 0;
  border-top: 1px solid var(--situate-line);
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
}
.example-sources li {
  display: flex;
  gap: var(--situate-space-2);
  align-items: baseline;
}
.example-sources svg {
  flex: none;
  inline-size: 1em;
  block-size: 1em;
}
.example-caption,
.context-field p {
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
  line-height: var(--situate-leading-body);
}
.next {
  justify-content: space-between;
}
.next > :only-child {
  margin-inline-start: auto;
}
.actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
}
.actions > button {
  display: inline-flex;
  align-items: center;
  gap: var(--situate-space-2);
}
.actions svg {
  width: 1em;
  height: 1em;
}
.compact,
.context-field {
  display: grid;
  min-width: 0;
}
.compact {
  gap: var(--situate-space-5);
}
.compact p {
  margin: 0;
}
.context-field {
  gap: var(--situate-space-2);
}
.context-field label {
  font-weight: var(--situate-weight-emphasis);
}
.context-field textarea {
  min-height: 7rem;
}
.about .actions {
  justify-content: space-between;
}
@media (max-width: 700px) {
  .explanation {
    gap: var(--situate-space-4);
  }
  .introduction h1 {
    font-size: clamp(1.9rem, 5vw, 2.4rem);
    line-height: 1.04;
  }
  .introduction p {
    margin-top: var(--situate-space-3);
  }
  .example-request {
    max-width: 100%;
  }
  .about .actions {
    flex-wrap: nowrap;
  }
  .about .actions > button[type="submit"] {
    justify-content: center;
  }
}
.legacy p {
  max-width: 58ch;
  line-height: var(--situate-leading-body);
}
@container setup-task (width > 390px) {
  .context-field textarea {
    min-height: 9rem;
  }
}
</style>
