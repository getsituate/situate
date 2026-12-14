<script setup lang="ts">
import { defineAsyncComponent, ref } from "vue";
import SetupFrame from "../onboarding/SetupFrame.vue";
import { accentStyle, type Accent } from "../settings/accents";
import "./workspace-entry.css";
const OnboardingWelcome = defineAsyncComponent(
  () => import("../onboarding/OnboardingWelcome.vue"),
);

const props = defineProps<{
  firstDay: boolean;
  intro?: boolean;
  accent: Accent;
  inert?: boolean;
}>();
const welcome = ref(props.intro);
const motionPaused = ref(false);
function finishWelcome() {
  welcome.value = false;
}
function focusCreation() {
  document.getElementById("create-title")?.focus({ preventScroll: true });
}
function hideWelcome(element: Element) {
  element.setAttribute("inert", "");
  element.setAttribute("aria-hidden", "true");
}
</script>

<template>
  <div
    class="setup-entry-host"
    :inert="inert || undefined"
    :class="{ 'motion-still': motionPaused }"
  >
    <Transition
      name="setup-entry"
      :duration="{ enter: 640, leave: 360 }"
      @before-leave="hideWelcome"
    >
      <OnboardingWelcome
        v-if="welcome"
        :paused="motionPaused"
        @toggle="motionPaused = !motionPaused"
        @finished="finishWelcome"
      />
      <SetupFrame
        v-else
        class="setup-entry-destination"
        :first-day="firstDay"
        @vue:mounted="focusCreation"
        continuous
        :step="0"
        :paused="motionPaused"
        :style="{
          ...accentStyle(accent),
          '--setup-accent': `var(--situate-${accent === 'violet' ? 'violet-deep' : accent})`,
        }"
        labelledby="create-title"
      >
        <slot />
      </SetupFrame>
    </Transition>
  </div>
</template>

<style scoped>
.setup-entry-host {
  position: relative;
  width: 100%;
  height: 100%;
  min-height: 0;
  overflow: hidden;
  background: var(--situate-paper);
}
.setup-entry-host > .setup-entry-leave-active {
  position: absolute;
  inset: 0;
  z-index: 1;
  pointer-events: none;
  transition: opacity 360ms cubic-bezier(0.22, 0.7, 0.25, 1);
}
.setup-entry-leave-to {
  opacity: 0;
}
.setup-entry-enter-active {
  --entry-ease: cubic-bezier(0.22, 0.7, 0.25, 1);
}
.setup-entry-enter-active :deep(.frame-header) {
  animation: entry-settle 360ms var(--entry-ease) both;
}
.setup-entry-enter-active :deep(.setup-steps) {
  animation: entry-settle 420ms 60ms var(--entry-ease) both;
}
.setup-entry-enter-active :deep(.frame-art) {
  animation: entry-settle 560ms 80ms var(--entry-ease) both;
}
.setup-entry-enter-active
  :deep(.setup-panel:where([data-transition-phase="idle"])) {
  animation: entry-settle 520ms 120ms var(--entry-ease) both;
}
.setup-entry-destination :deep(.setup-panel:has(input:focus, button:focus)) {
  animation: none;
}
@keyframes entry-settle {
  from {
    opacity: 0;
    transform: translateY(10px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}
.motion-still .setup-entry-leave-active {
  transition: none;
  opacity: 0;
}
.motion-still .setup-entry-enter-active :deep(*) {
  animation: none;
}
@media (prefers-reduced-motion: reduce) {
  .setup-entry-host > .setup-entry-leave-active {
    transition: none;
    opacity: 0;
  }
  .setup-entry-host .setup-entry-enter-active :deep(*) {
    animation: none;
  }
}
</style>
