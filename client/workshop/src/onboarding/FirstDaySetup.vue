<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from "vue";
import { SituateButton, SituateIcon, SituateTextarea } from "../ui";
import requestImage from "./media/email-request.webp";
import draftImage from "./media/email-draft.webp";
import pluginImage from "./media/plugin-chat.webp";
import copy from "../localization/en.first-day.json";
import type { FirstDayAction, FirstDayState } from "./first-day";

const props = defineProps<{
  step: "explanation" | "context";
  state: FirstDayState;
}>();
const emit = defineEmits<{ action: [action: FirstDayAction] }>();
const frames = {
  request: {
    label: copy.requestFrame,
    image: requestImage,
    alt: copy.requestAlt,
    caption: copy.requestCaption,
  },
  draft: {
    label: copy.draftFrame,
    image: draftImage,
    alt: copy.draftAlt,
    caption: copy.draftCaption,
  },
} as const;
const frame = ref<keyof typeof frames>("draft");
const showPlugins = computed(() => props.state.stage !== "overview");
const heading = ref<HTMLElement>();
async function focusHeading() {
  await nextTick();
  heading.value?.focus();
}
watch([() => props.step, showPlugins], focusHeading);
onMounted(focusHeading);
</script>

<template>
  <main
    v-if="step === 'explanation'"
    class="explanation"
    aria-labelledby="first-day-heading"
  >
    <div class="introduction">
      <h1 id="first-day-heading" ref="heading" tabindex="-1">
        {{ showPlugins ? copy.pluginHeading : copy.explanationHeading }}
      </h1>
      <p>{{ showPlugins ? copy.pluginIntro : copy.explanationIntro }}</p>
      <p>{{ showPlugins ? copy.pluginContext : copy.explanationSources }}</p>
    </div>
    <figure class="example" aria-labelledby="first-day-example-label">
      <div class="example-bar">
        <span id="first-day-example-label">{{
          showPlugins ? copy.pluginExample : copy.emailExample
        }}</span>
        <div
          v-if="!showPlugins"
          class="frame-choices"
          role="group"
          :aria-label="copy.screenshots"
        >
          <SituateButton
            v-for="(item, key) in frames"
            :key="key"
            variant="ghost"
            size="small"
            :aria-pressed="key === frame"
            aria-controls="first-day-example-image"
            @click="frame = key"
            >{{ item.label }}</SituateButton
          >
        </div>
      </div>
      <img
        id="first-day-example-image"
        :src="showPlugins ? pluginImage : frames[frame].image"
        :alt="showPlugins ? copy.pluginAlt : frames[frame].alt"
        width="840"
        height="590"
      />
      <figcaption :aria-live="showPlugins ? 'off' : 'polite'">
        {{ showPlugins ? copy.pluginCaption : frames[frame].caption }}
      </figcaption>
    </figure>
    <div class="actions next">
      <SituateButton
        v-if="showPlugins"
        class="explanation-back"
        variant="ghost"
        @click="emit('action', { type: 'back' })"
        >{{ copy.back }}</SituateButton
      >
      <SituateButton @click="emit('action', { type: 'continue' })"
        >{{ copy.next }} <SituateIcon name="forward"
      /></SituateButton>
    </div>
  </main>
  <main v-else class="context" aria-labelledby="first-day-context-title">
    <form
      class="context-form"
      @submit.prevent="emit('action', { type: 'open' })"
    >
      <h1 id="first-day-context-title" ref="heading" tabindex="-1">
        {{ copy.contextTitle }}
      </h1>
      <label for="first-day-brief">{{ copy.contextLabel }}</label>
      <SituateTextarea
        id="first-day-brief"
        :model-value="state.brief"
        :placeholder="copy.contextPlaceholder"
        rows="5"
        @update:model-value="
          emit('action', { type: 'brief', value: String($event) })
        "
      />
      <div class="actions">
        <SituateButton
          type="button"
          class="back"
          variant="ghost"
          @click="emit('action', { type: 'back' })"
          >{{ copy.back }}</SituateButton
        >
        <SituateButton type="submit"
          >{{ copy.open }} <SituateIcon name="forward"
        /></SituateButton>
      </div>
    </form>
  </main>
</template>

<style scoped>
.explanation {
  display: grid;
  gap: 24px clamp(28px, 4vw, 58px);
  align-items: center;
  margin: 0 auto;
  max-width: 1120px;
  padding-block: 4px 20px;
  grid-template-areas: "introduction example" "next example";
  grid-template-columns: minmax(0, 0.9fr) minmax(0, 1.6fr);
  grid-template-rows: 1fr auto;
}
.introduction {
  grid-area: introduction;
  align-self: end;
}
h1 {
  font: 600 clamp(2.2rem, 4.65vw, 4rem)/1.04 var(--situate-font-display);
  letter-spacing: var(--situate-tracking-heading);
  text-wrap: balance;
  margin: 0;
}
h1:focus {
  outline: none;
}
.introduction p {
  font-size: clamp(1rem, 1.4vw, 1.125rem);
  line-height: var(--situate-leading-body);
  max-width: 46ch;
  margin: 16px 0 0;
}
.introduction h1 + p {
  margin-top: 20px;
}
.example {
  grid-area: example;
  display: grid;
  gap: 10px;
  margin: 0;
  min-width: 0;
}
.example-bar {
  display: flex;
  min-height: var(--situate-target-min);
  align-items: center;
  flex-wrap: wrap;
  justify-content: space-between;
  column-gap: 12px;
  row-gap: 4px;
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
}
.frame-choices {
  display: flex;
  gap: 2px;
  flex-wrap: wrap;
}
.frame-choices button[aria-pressed="true"] {
  background: var(--situate-lilac);
  color: var(--situate-violet-deep);
}
.example img {
  display: block;
  width: 100%;
  height: auto;
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-note);
  background: var(--situate-surface);
  box-shadow: 0 12px 28px rgb(48 32 62 / 0.07);
}
.example figcaption {
  font-size: var(--situate-text-small);
  color: var(--situate-muted);
  line-height: var(--situate-leading-body);
}
.next {
  grid-area: next;
  align-self: start;
}
.explanation-back:hover {
  background: var(--situate-lilac);
  color: var(--situate-ink);
}
.actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}
.actions > button {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}
.actions svg {
  width: 1em;
  height: 1em;
}
.context-form {
  display: grid;
  gap: 12px;
}
.context-form h1 {
  margin-bottom: 10px;
  font-size: clamp(1.6rem, 3vw, 2.4rem);
  line-height: 1.12;
}
.context-form label {
  font-weight: var(--situate-weight-emphasis);
}
.context-form textarea {
  resize: vertical;
  min-height: 9rem;
}
.context-form .actions {
  justify-content: flex-end;
  margin-top: 6px;
}
.context-form .back {
  margin-inline-end: auto;
}
@container setup-task (max-width: 750px) {
  .explanation {
    grid-template-columns: minmax(0, 1fr);
    grid-template-areas: "introduction" "example" "next";
    grid-template-rows: auto;
  }
}
@container setup-task (max-width: 390px) {
  .context-form textarea {
    min-height: 7rem;
  }
}
</style>
