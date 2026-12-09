<script setup lang="ts">
import { computed, useId } from "vue";
import { SituateButton, SituateIcon } from "../ui";
import bend from "../brand/bend/svg/carry-welcome.svg";
import page from "../brand/assets/page.svg";
import calendar from "../brand/assets/desk-calendar.svg";
import folder from "../brand/assets/collection-folder.svg";
import copy from "../localization/en.first-steps.json";
import type { FirstStep } from "./first-day";

const props = defineProps<{ suggestions: FirstStep[] }>();
const emit = defineEmits<{ start: [suggestion: FirstStep]; hide: [] }>();
const title = useId();
const categories = [
  { id: "explore", art: calendar, suggestions: ["plugins", "week"] },
  { id: "content", art: folder, suggestions: ["email", "documents", "notes"] },
] as const;
const groups = computed(() =>
  categories
    .map((group) => ({
      ...group,
      suggestions: group.suggestions.filter((id) =>
        props.suggestions.includes(id),
      ),
    }))
    .filter((group) => group.suggestions.length),
);
const icons = {
  plugins: "plugins",
  email: "mail",
  documents: "folder",
  notes: "notes",
  week: "calendar",
} as const;
</script>

<template>
  <section class="first-steps" :aria-labelledby="title">
    <header class="welcome-panel">
      <h2 :id="title" tabindex="-1">{{ copy.heading }}</h2>
      <div class="welcome-art" aria-hidden="true">
        <img :src="page" alt="" class="loose-page" />
        <img :src="bend" alt="" class="bend" />
      </div>
    </header>
    <div class="groups">
      <section
        v-for="group in groups"
        :key="group.id"
        class="group"
        :aria-labelledby="`${title}-${group.id}`"
      >
        <header class="group-heading">
          <img :src="group.art" alt="" />
          <h3 :id="`${title}-${group.id}`">{{ copy.groups[group.id] }}</h3>
        </header>
        <ul role="list">
          <li v-for="suggestion in group.suggestions" :key="suggestion">
            <SituateButton
              variant="plain"
              class="suggestion"
              @click="emit('start', suggestion)"
            >
              <SituateIcon :name="icons[suggestion]" class="suggestion-icon" />
              <span>{{ copy.items[suggestion].label }}</span>
              <SituateIcon name="forward" class="forward" />
            </SituateButton>
          </li>
        </ul>
      </section>
    </div>
    <SituateButton
      variant="ghost"
      size="small"
      class="dismiss"
      @click="emit('hide')"
      >{{ copy.hide }}</SituateButton
    >
  </section>
</template>

<style scoped>
.first-steps {
  container: first-steps / inline-size;
  margin-block-end: var(--situate-space-4);
}
.welcome-panel {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 0.85fr);
  align-items: center;
  min-block-size: 154px;
  padding-inline: var(--situate-space-8) var(--situate-space-3);
  border-radius: var(--situate-radius-dialog);
  background: color-mix(
    in srgb,
    var(--situate-lilac) 78%,
    var(--situate-surface)
  );
}
h2 {
  position: relative;
  z-index: 1;
  max-inline-size: 13ch;
  margin: var(--situate-space-4) 0;
  color: var(--situate-ink);
  font: var(--situate-weight-display)
    clamp(1.65rem, 6.8cqi, 2.65rem)/var(--situate-leading-heading)
    var(--situate-font-display);
  letter-spacing: var(--situate-tracking-heading);
  text-wrap: balance;
}
h2:focus {
  outline: none;
}
.welcome-art {
  position: relative;
  isolation: isolate;
  display: grid;
  place-items: center;
  justify-self: stretch;
  min-inline-size: 0;
}
.welcome-art::before {
  content: "";
  position: absolute;
  z-index: -1;
  inset-inline: 8%;
  inset-block: 14% 12%;
  border-radius: 58% 42% 48% 52% / 63% 45% 55% 37%;
  background: color-mix(in srgb, var(--situate-peach) 74%, var(--situate-note));
}
.bend {
  display: block;
  inline-size: clamp(112px, 26cqi, 162px);
  max-inline-size: 100%;
}
.loose-page {
  position: absolute;
  inset-inline-start: 10%;
  inset-block-end: 12%;
  inline-size: clamp(32px, 10cqi, 64px);
  transform: rotate(-15deg);
}
.groups {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 224px), 1fr));
  gap: var(--situate-space-4);
  margin-block-start: var(--situate-space-6);
}
.group {
  min-inline-size: 0;
  padding: var(--situate-space-3);
  border: var(--situate-stroke-divider) solid var(--situate-line);
  border-radius: var(--situate-radius-note);
  background: color-mix(
    in srgb,
    var(--situate-paper) 50%,
    var(--situate-surface)
  );
}
.group-heading {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-block-size: 40px;
  margin-block-end: var(--situate-space-1);
}
.group-heading img {
  flex: none;
  inline-size: 42px;
  block-size: 36px;
  object-fit: contain;
}
h3 {
  margin: 0;
  font-size: var(--situate-text-body);
  font-weight: var(--situate-weight-heading);
  overflow-wrap: anywhere;
}
ul {
  list-style: none;
  padding: 0;
  margin: 0;
  display: grid;
  gap: 2px;
}
.suggestion {
  inline-size: 100%;
  min-inline-size: 0;
  min-block-size: var(--situate-target-min);
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-2);
  padding: var(--situate-space-2);
  border: 0;
  border-radius: var(--situate-radius-small);
  background: transparent;
  color: var(--situate-ink);
  text-align: start;
  font: inherit;
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
  overflow-wrap: anywhere;
  cursor: pointer;
}
.suggestion:hover {
  background: var(--situate-surface);
}
.suggestion:focus-visible {
  outline: var(--situate-stroke-focus) solid
    var(--situate-accent-strong, var(--situate-violet-deep));
  outline-offset: var(--situate-focus-offset);
}
.suggestion-icon,
.forward {
  inline-size: 17px;
  block-size: 17px;
}
.suggestion-icon {
  color: var(--situate-accent-strong, var(--situate-violet-deep));
}
.forward {
  color: var(--situate-muted);
}
.dismiss {
  display: block;
  margin-block-start: var(--situate-space-1);
  margin-inline-start: auto;
  color: var(--situate-muted);
}
.dismiss:hover {
  background: var(--situate-paper);
  color: var(--situate-ink);
}
@container first-steps (max-width: 500px) {
  .welcome-panel {
    min-block-size: 112px;
    grid-template-columns: minmax(0, 1fr) minmax(0, 0.8fr);
    padding-inline: var(--situate-space-4) var(--situate-space-2);
  }
  .bend {
    inline-size: clamp(100px, 25cqi, 130px);
  }
  .groups {
    gap: var(--situate-space-2);
    margin-block-start: var(--situate-space-4);
  }
  .group {
    padding: var(--situate-space-2);
  }
  .group-heading {
    min-block-size: 34px;
  }
  .group-heading img {
    inline-size: 36px;
    block-size: 30px;
  }
}
@container first-steps (max-width: 390px) {
  .loose-page {
    display: none;
  }
}
</style>
