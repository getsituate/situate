<script setup lang="ts">
import "@situate/localization/onboarding";
import { computed } from "vue";
import { t } from "@situate/localization";
const c = computed(() => ({
  progress: t("onboarding.progress"),
  done: t("onboarding.progress.done"),
  steps: [
    t("workspace.createAWorkspace"),
    t("onboarding.steps.access"),
    t("onboarding.steps.method"),
    t("onboarding.steps.sources"),
    t("onboarding.steps.support"),
  ],
}));
import type { SetupTransitionFrame } from "./setup-transition";
const props = defineProps<{
  step: number;
  transition?: SetupTransitionFrame;
  firstDay?: boolean;
}>();
const steps = computed(() =>
  props.firstDay
    ? [
        t("workspace.createAWorkspace"),
        t("onboarding.steps.access"),
        t("firstDay.steps.explanation"),
        t("firstDay.steps.about"),
      ]
    : c.value.steps,
);
const completed = (i: number) =>
  i < props.step ||
  !!(
    props.transition &&
    i === props.transition.from &&
    props.transition.check > 0
  );
const activation = (i: number) =>
  props.transition && i === props.transition.to
    ? props.transition.activation
    : 1;
</script>
<template>
  <nav
    :aria-label="c.progress"
    class="setup-steps"
    :class="{ 'first-day-steps': firstDay }"
  >
    <ol>
      <li
        v-for="(label, i) in steps"
        :key="label"
        :class="{ active: i === step, done: completed(i) }"
        :aria-current="i === step ? 'step' : undefined"
      >
        <span class="number" aria-hidden="true">
          <span
            v-if="i === step && !completed(i)"
            class="badge-fill"
            :style="{
              opacity: activation(i),
              transform: `scale(${0.9 + 0.1 * activation(i)})`,
            }"
          />
          <svg v-if="completed(i)" class="check" viewBox="0 0 24 24">
            <path
              d="m6 12 4 4 8-8"
              pathLength="1"
              :style="{
                strokeDashoffset:
                  transition && i === transition.from
                    ? 1 - transition.check
                    : 0,
              }"
            />
          </svg>
          <span
            v-else
            :style="
              i === step
                ? {
                    color: `color-mix(in srgb, var(--situate-accent-on, var(--situate-surface)) ${activation(i) * 100}%, var(--situate-muted))`,
                  }
                : undefined
            "
            >{{ i + 1 }}</span
          >
          <svg
            v-if="transition && i === transition.from && transition.sparkle > 0"
            class="sparkles"
            viewBox="0 0 60 60"
            :style="{ opacity: transition.sparkle }"
          >
            <line
              v-for="(angle, index) in [-30, 0, 30, 150, 180, 210]"
              :key="angle"
              :transform="`rotate(${angle} 30 30)`"
              x1="30"
              x2="30"
              :y1="30 - transition.sparkleRadius"
              :y2="27 - transition.sparkleRadius"
              :class="{ warm: index % 2 }"
            />
          </svg>
        </span>
        <span class="step-label"
          ><span class="step-measure" aria-hidden="true">{{ label }}</span
          ><span class="step-text"
            >{{ label
            }}<span v-if="completed(i)" class="sr-only">
              · {{ c.done }}</span
            ></span
          ></span
        >
      </li>
    </ol>
    <p v-if="firstDay" class="compact-step" aria-hidden="true">
      {{ steps[step] }}
    </p>
  </nav>
</template>
<style scoped>
.setup-steps {
  container: setup-progress / inline-size;
  max-width: 1280px;
  margin: var(--situate-space-7) auto 0;
}
ol {
  display: flex;
  justify-content: space-between;
  gap: var(--situate-space-6);
  list-style: none;
  padding: 0;
  margin: 0;
}
li {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2-5);
  font-size: var(--situate-text-caption);
  line-height: var(--situate-leading-compact);
  color: var(--situate-muted);
}
.compact-step {
  display: none;
}
.step-label {
  display: grid;
  white-space: nowrap;
}
.step-text,
.step-measure {
  grid-area: 1 / 1;
}
.step-measure {
  font-weight: 650;
  visibility: hidden;
}
.number {
  position: relative;
  isolation: isolate;
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 30px;
  height: 30px;
  border-radius: 50%;
  border: 1px solid var(--situate-line);
}
.active {
  color: var(--situate-ink);
  font-weight: 650;
}
.active:not(.done) .number {
  border-color: transparent;
}
.badge-fill {
  position: absolute;
  inset: -1px;
  z-index: -1;
  border-radius: inherit;
  background: var(--setup-accent, var(--situate-violet-deep));
}
.check {
  width: 20px;
  height: 20px;
  fill: none;
  stroke: currentColor;
  stroke-width: 2;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.check path {
  stroke-dasharray: 1;
}
.sparkles {
  position: absolute;
  width: 60px;
  height: 60px;
  left: 50%;
  top: 50%;
  transform: translate(-50%, -50%);
  overflow: visible;
  pointer-events: none;
  stroke: var(--situate-violet);
  stroke-width: 2;
  stroke-linecap: round;
}
.sparkles .warm {
  stroke: var(--situate-tangerine);
}
.done .number {
  background: var(--situate-surface);
  color: var(--situate-ink);
}
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
@container setup-progress (max-width: 960px) {
  ol {
    display: grid;
    grid-template-columns: repeat(5, minmax(0, 1fr));
    gap: var(--situate-space-4);
  }
  .first-day-steps ol {
    grid-template-columns: repeat(4, minmax(0, 1fr));
  }
  li {
    flex-direction: column;
    gap: var(--situate-space-2);
  }
  .step-label {
    white-space: normal;
    text-align: center;
    text-wrap: balance;
  }
}
@container setup-progress (max-width: 500px) {
  ol {
    gap: var(--situate-space-2);
  }
  li {
    font-size: var(--situate-text-fine);
  }
  .step-label {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
  .setup-steps:not(.first-day-steps) .active .step-label {
    position: static;
    width: auto;
    height: auto;
    overflow: visible;
    clip-path: none;
  }
  .compact-step {
    display: block;
    margin: var(--situate-space-2) 0 0;
    text-align: center;
    font-size: var(--situate-text-small);
    font-weight: var(--situate-weight-emphasis);
    line-height: var(--situate-leading-compact);
  }
}
@media (max-width: 500px) {
  .setup-steps {
    margin-top: var(--situate-space-4-5);
  }
}
</style>
