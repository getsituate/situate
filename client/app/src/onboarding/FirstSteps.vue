<script setup lang="ts">
import { computed, inject, ref, useId, useTemplateRef } from "vue";
import { SituateButton, SituateIcon, SituateIconButton } from "@situate/ui";
import { t } from "@situate/localization";
import bend from "../../../../design/brand/bend/svg/carry-welcome.svg";
import { firstStepLabel, type FirstStepChoice } from "./first-day";
import { mobileOnboarding } from "./platform";

const mobile = inject(mobileOnboarding, undefined);
const props = defineProps<{
  suggestions: readonly FirstStepChoice[];
  recommended: readonly FirstStepChoice[];
  starting: boolean;
}>();
const emit = defineEmits<{
  start: [suggestion: FirstStepChoice];
  dismiss: [suggestion: FirstStepChoice];
  hide: [];
}>();
const title = useId();
const expanded = ref(false);
const panel = useTemplateRef<HTMLElement>("panel");
function focusRecommended() {
  const target = panel.value?.querySelector<HTMLButtonElement>(
    ".method-entry:not(:disabled)",
  );
  target?.focus({ preventScroll: true });
  return !!target;
}
defineExpose({ focusRecommended });
const recommendationIcons = {
  workingMethod: "notes",
  captureTask: "tasks",
  taskView: "plugins",
  notes: "notes",
  theme: "sun",
  documents: "folder",
  email: "chat",
  plugins: "plugins",
} as const;
const categories = [
  { id: "explore", suggestions: ["taskView", "theme", "plugins"] },
  {
    id: "content",
    suggestions: ["captureTask", "notes", "email", "documents"],
  },
] as const;
const groups = computed(() =>
  categories
    .map(({ id, suggestions }) => ({
      id,
      suggestions: suggestions.filter(
        (item) =>
          !props.recommended.includes(item) && props.suggestions.includes(item),
      ),
    }))
    .filter(({ suggestions }) => suggestions.length),
);
</script>

<template>
  <section
    ref="panel"
    class="first-steps"
    :aria-labelledby="title"
    :aria-busy="starting"
  >
    <header class="intro" :class="{ 'with-companion': !mobile }">
      <h2 :id="title" data-first-steps-heading tabindex="-1">
        {{ t("firstSteps.heading") }}
      </h2>
      <img v-if="!mobile" :src="bend" alt="" />
    </header>
    <div class="recommendations">
      <div
        v-for="suggestion in recommended"
        :key="suggestion"
        class="step-row recommended"
      >
        <SituateButton
          variant="plain"
          class="method-entry"
          :data-first-step="suggestion"
          :disabled="starting"
          @click="emit('start', suggestion)"
        >
          <SituateIcon :name="recommendationIcons[suggestion]" />
          <span>{{ firstStepLabel(suggestion) }}</span>
          <SituateIcon name="forward" />
        </SituateButton>
        <SituateIconButton
          icon="close"
          class="dismiss-suggestion"
          :label="
            t('firstSteps.dismissOne', {
              suggestion: firstStepLabel(suggestion),
            })
          "
          :disabled="starting"
          @click="emit('dismiss', suggestion)"
        />
      </div>
    </div>
    <div class="utilities">
      <SituateButton
        v-if="groups.length"
        variant="plain"
        class="utility more"
        :aria-expanded="expanded"
        :aria-controls="`${title}-suggestions`"
        @click="expanded = !expanded"
      >
        <SituateIcon name="forward" />{{ t("firstSteps.more") }}
      </SituateButton>
      <SituateButton
        variant="plain"
        class="utility dismiss"
        @click="emit('hide')"
      >
        {{ t("firstSteps.hide") }}
      </SituateButton>
    </div>
    <div
      v-if="groups.length"
      v-show="expanded"
      :id="`${title}-suggestions`"
      class="suggestions"
    >
      <section
        v-for="group in groups"
        :key="group.id"
        :aria-labelledby="`${title}-${group.id}`"
      >
        <h3 :id="`${title}-${group.id}`">
          {{
            t(
              group.id === "explore"
                ? "firstSteps.explore"
                : "firstSteps.content",
            )
          }}
        </h3>
        <ul role="list">
          <li
            v-for="suggestion in group.suggestions"
            :key="suggestion"
            class="step-row"
          >
            <SituateButton
              variant="plain"
              class="suggestion"
              :data-first-step="suggestion"
              :disabled="starting"
              @click="emit('start', suggestion)"
            >
              {{ firstStepLabel(suggestion) }}
            </SituateButton>
            <SituateIconButton
              icon="close"
              class="dismiss-suggestion"
              :label="
                t('firstSteps.dismissOne', {
                  suggestion: firstStepLabel(suggestion),
                })
              "
              :disabled="starting"
              @click="emit('dismiss', suggestion)"
            />
          </li>
        </ul>
      </section>
    </div>
  </section>
</template>

<style scoped>
.first-steps {
  container: first-steps / inline-size;
  margin-block-end: var(--situate-space-4);
}
.intro {
  display: grid;
  gap: var(--situate-space-4);
  align-items: center;
  margin-block-end: var(--situate-space-6);
}
.intro.with-companion {
  grid-template-columns: minmax(0, 1fr) auto;
}
.intro img {
  display: block;
  inline-size: clamp(52px, 13cqi, 84px);
}
h2 {
  margin: 0;
  color: var(--situate-ink);
  font: var(--situate-weight-display)
    clamp(1.65rem, 6.4cqi, 2.4rem)/var(--situate-leading-heading)
    var(--situate-font-display);
  letter-spacing: var(--situate-tracking-heading);
  text-wrap: balance;
}
h2:focus {
  outline: none;
}
.recommendations {
  display: grid;
  gap: var(--situate-space-2);
}
.step-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
}
.step-row.recommended {
  border: 1px solid var(--situate-control-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-surface);
  padding-inline-end: var(--situate-space-1);
}
.dismiss-suggestion {
  color: var(--situate-muted);
}
.method-entry {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-3);
  inline-size: 100%;
  min-block-size: 54px;
  border: 0;
  border-radius: var(--situate-radius-control);
  padding: var(--situate-space-3) var(--situate-space-4);
  background: transparent;
  color: var(--situate-ink);
  text-align: start;
  font-size: var(--situate-text-body);
  font-weight: var(--situate-weight-heading);
  white-space: normal;
  overflow-wrap: anywhere;
}
.method-entry:hover,
.suggestion:hover,
.utility:hover {
  background: var(--situate-paper);
}
.method-entry:focus-visible,
.suggestion:focus-visible,
.utility:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-accent-strong);
  outline-offset: var(--situate-focus-offset);
}
.method-entry svg {
  inline-size: 18px;
  block-size: 18px;
}
.method-entry svg:first-child {
  color: var(--situate-accent-strong);
}
.method-entry svg:last-child {
  color: var(--situate-muted);
}
.utilities {
  display: flex;
  justify-content: space-between;
  flex-wrap: wrap;
  column-gap: var(--situate-space-2);
  margin-block-start: var(--situate-space-1);
}
.utility {
  display: inline-flex;
  align-items: center;
  min-block-size: var(--situate-target-min);
  border: 0;
  border-radius: var(--situate-radius-small);
  background: transparent;
  padding-inline: var(--situate-space-2);
  color: var(--situate-muted);
  text-align: start;
  font-size: var(--situate-text-small);
  white-space: normal;
}
.utility svg {
  inline-size: 14px;
  block-size: 14px;
}
.more {
  gap: var(--situate-space-1);
}
.more[aria-expanded="true"] svg {
  rotate: 90deg;
}
.dismiss {
  margin-inline-start: auto;
}
.suggestions {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 210px), 1fr));
  gap: var(--situate-space-4) var(--situate-space-6);
  padding-block: var(--situate-space-3);
  border-block-start: 1px solid var(--situate-line);
}
h3 {
  margin: 0 0 var(--situate-space-1);
  padding-inline: var(--situate-space-2);
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-heading);
}
ul {
  list-style: none;
  margin: 0;
  padding: 0;
}
.suggestion {
  display: flex;
  align-items: center;
  justify-content: start;
  min-block-size: var(--situate-target-min);
  border: 0;
  border-radius: var(--situate-radius-small);
  background: transparent;
  color: var(--situate-ink);
  font: inherit;
  font-size: var(--situate-text-small);
  inline-size: 100%;
  padding: var(--situate-space-2);
  text-align: start;
  white-space: normal;
  overflow-wrap: anywhere;
}
@container first-steps (max-width: 380px) {
  .intro {
    margin-block-end: var(--situate-space-4);
  }
}
</style>
