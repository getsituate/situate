<script setup lang="ts">
import "@situate/localization/onboarding";
import { t } from "@situate/localization";
import { SituateButton, SituateIcon, SituateTextarea } from "@situate/ui";
import { computed, onMounted, ref, useId, watch } from "vue";
import SetupTask from "./SetupTask.vue";
import { firstDayExamples } from "./first-day-examples";

const props = defineProps<{
  stage: "overview" | "plugins" | "about" | "legacy";
  context: string;
  busy?: boolean;
}>();
const emit = defineEmits<{
  next: [];
  skip: [];
  back: [];
  open: [];
  create: [];
  workspaces: [];
  "update:context": [context: string];
}>();

const id = useId();
const heading = ref<HTMLElement>();
function focusHeading() {
  const content = heading.value?.closest(".setup-task-scroll");
  if (content) content.scrollTop = 0;
  heading.value?.focus({ preventScroll: true });
}
const examples = computed(firstDayExamples);
// Keep the published overview and plugin checkpoints. Only the pages within
// the overview are local to this presentation.
const overviewPage = ref(0);
const lastPage = computed(() => examples.value.length - 1);
const page = computed(() =>
  props.stage === "plugins" ? lastPage.value : overviewPage.value,
);
const example = computed(() => examples.value[page.value]!);
const messages = computed(() => ({
  request: t("onboarding.firstDay.request.label"),
  result: t("onboarding.firstDay.result.label"),
}));
const selected = ref<"request" | "result">("request");
const filters = ref<string[]>([]);
const recipes = computed(() => {
  const current = example.value;
  if (current.id !== "recipes") return [];
  return current.result.recipes.filter(({ tags }) =>
    filters.value.every((filter) => tags.some((tag) => tag === filter)),
  );
});
function toggleFilter(filter: string) {
  filters.value = filters.value.includes(filter)
    ? filters.value.filter((tag) => tag !== filter)
    : [...filters.value, filter];
}

function turnPage(direction: "back" | "next") {
  const target = page.value + (direction === "back" ? -1 : 1);
  if (props.stage === "overview" && target >= 0 && target < lastPage.value) {
    overviewPage.value = target;
  } else if (direction === "back") emit("back");
  else emit("next");
}

onMounted(focusHeading);
watch(
  () => props.stage,
  (stage, previous) => {
    if (stage === "overview")
      overviewPage.value = previous === "plugins" ? lastPage.value - 1 : 0;
  },
);
watch(
  [() => props.stage, page],
  () => {
    selected.value = "request";
    filters.value = [];
    focusHeading();
  },
  { flush: "post" },
);
</script>

<template>
  <SetupTask
    v-if="stage === 'overview' || stage === 'plugins'"
    role="region"
    :aria-labelledby="`${id}-heading`"
  >
    <div class="explanation-content">
      <div class="introduction">
        <span class="example-story">{{ t("onboarding.firstDay.story") }}</span>
        <span :id="`${id}-position`" hidden>{{
          t("onboarding.firstDay.position", {
            current: page + 1,
            total: examples.length,
          })
        }}</span>
        <h1
          :id="`${id}-heading`"
          ref="heading"
          tabindex="-1"
          :aria-describedby="`${id}-position`"
        >
          {{ example.title }}
        </h1>
        <p>{{ example.intro }}</p>
      </div>
      <div class="example">
        <div class="example-bar">
          <div class="frame-choices" role="group" :aria-label="example.title">
            <SituateButton
              v-for="(label, key) in messages"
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
        <div :id="`${id}-message`" class="example-thread" aria-live="polite">
          <p v-if="selected === 'request'" class="example-request">
            {{ example.request }}
          </p>
          <template v-else-if="example.id === 'note'">
            <strong>{{ example.result.name }}</strong>
            <ul class="note-lines">
              <li v-for="line in example.result.lines" :key="line">
                {{ line }}
              </li>
            </ul>
          </template>
          <ul
            v-else-if="example.id === 'tasks'"
            class="example-rows"
            role="list"
          >
            <li v-for="task in example.result.items" :key="task">
              {{ task }} <span>{{ example.result.due }}</span>
            </li>
          </ul>
          <template v-else-if="example.id === 'shopping'">
            <p class="example-reply">{{ example.result.message }}</p>
            <ul class="example-sources" role="list">
              <li
                v-for="(source, index) in example.result.sources"
                :key="source"
              >
                <SituateIcon :name="index === 0 ? 'notes' : 'check'" />
                {{ source }}
              </li>
            </ul>
          </template>
          <template v-else-if="example.id === 'calendar'">
            <strong>{{ example.result.source }}</strong>
            <p class="example-reply">{{ example.result.message }}</p>
            <p class="example-caption">{{ example.result.requirement }}</p>
          </template>
          <template v-else>
            <p class="example-caption">{{ example.result.preview }}</p>
            <div class="recipe-header">
              <strong>{{ example.result.name }}</strong>
              <div class="frame-choices">
                <SituateButton
                  v-for="filter in example.result.filters"
                  :key="filter"
                  variant="ghost"
                  size="small"
                  :aria-pressed="filters.includes(filter)"
                  @click="toggleFilter(filter)"
                >
                  {{ filter }}
                </SituateButton>
              </div>
            </div>
            <ul class="example-rows" role="list">
              <li v-for="recipe in recipes" :key="recipe.name">
                {{ recipe.name }}
                <span>{{ recipe.tags.join(" · ") }}</span>
              </li>
            </ul>
          </template>
        </div>
      </div>
    </div>
    <template #progress>
      <div class="example-progress" aria-hidden="true">
        <span
          v-for="(item, index) in examples"
          :key="item.id"
          :class="{ current: index === page }"
        ></span>
      </div>
    </template>
    <template #actions>
      <SituateButton
        variant="ghost"
        :disabled="busy"
        @click="turnPage('back')"
        >{{ t("onboarding.back") }}</SituateButton
      >
      <SituateButton variant="ghost" :disabled="busy" @click="emit('skip')">
        {{ t("onboarding.firstDay.skip") }}
      </SituateButton>
      <SituateButton :busy="busy" @click="turnPage('next')">{{
        t("onboarding.continue")
      }}</SituateButton>
    </template>
  </SetupTask>
  <SetupTask v-else-if="stage === 'about'">
    <form
      :id="`${id}-about`"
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
    </form>
    <template #actions>
      <SituateButton variant="ghost" :disabled="busy" @click="emit('back')">{{
        t("onboarding.back")
      }}</SituateButton>
      <SituateButton type="submit" :form="`${id}-about`" :busy="busy">{{
        t("onboarding.firstDay.about.finish")
      }}</SituateButton>
    </template>
  </SetupTask>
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
.explanation-content {
  display: grid;
  gap: var(--situate-space-3);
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
  gap: var(--situate-space-1);
  margin: 0;
  min-width: 0;
}
.note-lines {
  margin: 0;
  padding-inline-start: var(--situate-space-4);
}
.example-rows {
  list-style: none;
  padding: 0;
  margin: 0;
}
.example-rows li {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: baseline;
  gap: var(--situate-space-1) var(--situate-space-3);
  padding-block: var(--situate-space-2);
}
.example-rows li + li {
  border-top: 1px solid var(--situate-line);
}
.example-rows span {
  font-size: var(--situate-text-small);
  color: var(--situate-violet-deep);
  background: var(--situate-lilac);
  padding: var(--situate-space-1) var(--situate-space-2);
  border-radius: var(--situate-radius-control);
}
.recipe-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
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
  gap: var(--situate-space-2);
  padding: var(--situate-space-4);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-note);
  background: var(--situate-paper);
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
.example-story {
  display: block;
  margin-bottom: var(--situate-space-2);
  color: var(--situate-muted);
}
.example-progress {
  display: flex;
  justify-content: center;
  gap: var(--situate-space-2);
  margin-block: var(--situate-space-3);
}
.example-progress span {
  box-sizing: border-box;
  width: var(--situate-space-2);
  height: var(--situate-space-2);
  border: var(--situate-stroke-divider) solid var(--situate-muted);
  border-radius: 50%;
}
.example-progress .current {
  border-width: var(--situate-space-1);
  border-color: var(--situate-violet-deep);
}
.actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--situate-space-2);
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
@container setup-task (max-width: 420px) {
  .example-thread {
    padding: var(--situate-space-3);
  }
  .example-thread:has(.example-request) {
    background: transparent;
    border: 0;
    padding: 0;
  }
  .example-request {
    max-width: 100%;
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
