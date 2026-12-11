<script setup lang="ts">
import { computed, ref, useId } from "vue";
import { SituateButton, SituateIcon } from "../ui";
import bend from "../brand/bend/svg/carry-welcome.svg";
import copy from "../localization/en.first-steps.json";
import type { FirstStep } from "./first-day";

const props = defineProps<{
  suggestions: FirstStep[];
  teachMethod: boolean;
  mobile?: boolean;
}>();
const emit = defineEmits<{
  start: [suggestion: FirstStep];
  hide: [];
  teach: [];
}>();
const title = useId();
const expanded = ref(false);
const categories = [
  { id: "explore", suggestions: ["plugins", "week"] },
  { id: "content", suggestions: ["email", "documents", "notes"] },
] as const;
const groups = computed(() =>
  categories
    .map(({ id, suggestions }) => ({
      id,
      suggestions: suggestions.filter((item) =>
        props.suggestions.includes(item),
      ),
    }))
    .filter(({ suggestions }) => suggestions.length),
);
</script>

<template>
  <section class="first-steps" :aria-labelledby="title">
    <header class="intro" :class="{ 'with-companion': !mobile }">
      <h2 :id="title" tabindex="-1">{{ copy.heading }}</h2>
      <img v-if="!mobile" class="companion" :src="bend" alt="" />
    </header>
    <SituateButton
      v-if="teachMethod"
      variant="plain"
      class="method-entry"
      data-teach-method
      @click="emit('teach')"
    >
      <SituateIcon name="notes" />
      <span>{{ copy.workingMethod.label }}</span>
      <SituateIcon name="forward" />
    </SituateButton>
    <div class="utilities">
      <SituateButton
        v-if="groups.length"
        variant="plain"
        class="utility more"
        :aria-expanded="expanded"
        :aria-controls="`${title}-suggestions`"
        @click="expanded = !expanded"
      >
        <SituateIcon name="forward" />{{ copy.more }}
      </SituateButton>
      <SituateButton
        variant="plain"
        class="utility dismiss"
        @click="emit('hide')"
      >
        {{ copy.hide }}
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
        <h3 :id="`${title}-${group.id}`">{{ copy.groups[group.id] }}</h3>
        <ul role="list">
          <li v-for="suggestion in group.suggestions" :key="suggestion">
            <SituateButton
              variant="plain"
              class="suggestion"
              @click="emit('start', suggestion)"
            >
              {{ copy.items[suggestion].label }}
            </SituateButton>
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
  position: relative;
  margin-block-end: var(--situate-space-6);
}
.intro.with-companion {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: var(--situate-space-4);
  align-items: center;
}
.companion {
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
.method-entry {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-3);
  inline-size: 100%;
  min-block-size: 56px;
  border: 1px solid var(--situate-control-line);
  border-radius: var(--situate-radius-control);
  padding: var(--situate-space-3) var(--situate-space-4);
  background: var(--situate-surface);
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
