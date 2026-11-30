<script setup lang="ts">
import {
  onBeforeUnmount,
  onMounted,
  ref,
  useId,
  useTemplateRef,
  watch,
} from "vue";
import { t } from "@situate/localization";
import { SituateButton } from "@situate/ui";
import pointing from "../../../../../design/brand/bend/svg/point-curious.svg?raw";
import resting from "../../../../../design/brand/bend/svg/rest-welcome.svg?raw";

const props = defineProps<{
  compact?: boolean;
  covered?: boolean;
}>();
defineEmits<{ settings: [] }>();
const id = useId();
const settings = useTemplateRef<InstanceType<typeof SituateButton>>("settings");
defineExpose({ focus: () => settings.value?.element?.focus() });
const gesture = pointing
  .replace(/<title[^>]*>[^<]*<\/title>/, "")
  .replaceAll("bend-point-curious", `access-gesture-${id}`)
  .replace(
    'width="320" height="320"',
    'x="40" y="-26" width="272" height="272"',
  );
const still = resting
  .replace(/<title[^>]*>[^<]*<\/title>/, "")
  .replaceAll("bend-rest-welcome", `access-still-${id}`);
const stage = ref<SVGSVGElement>();
let animations: Animation[] = [];
let preference: MediaQueryList | undefined;
function settle() {
  for (const animation of animations) animation.cancel();
  animations = [];
}
function visibility() {
  if (document.hidden || preference?.matches) settle();
}
watch(
  () => props.covered,
  (covered) => {
    if (covered) settle();
  },
);
onMounted(() => {
  preference = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  const arm = stage.value?.querySelector('[data-bend-part="right-arm"]');
  const bubble = stage.value?.querySelector(".speech-prop");
  if (
    !arm?.animate ||
    !bubble?.animate ||
    props.covered ||
    document.hidden ||
    !preference ||
    preference.matches
  )
    return;
  const timing = { duration: 1150, easing: "ease-in-out" };
  animations = [
    arm.animate(
      [
        { transform: "rotate(0deg)" },
        { offset: 0.3, transform: "rotate(5deg)" },
        { offset: 0.48, transform: "rotate(-4deg)" },
        { offset: 0.78, transform: "rotate(1deg)" },
        { transform: "rotate(0deg)" },
      ],
      timing,
    ),
    bubble.animate(
      [
        { transform: "rotate(4deg)" },
        { offset: 0.46, transform: "rotate(4deg)" },
        { offset: 0.63, transform: "rotate(13deg)" },
        { offset: 0.86, transform: "rotate(2deg)" },
        { transform: "rotate(4deg)" },
      ],
      timing,
    ),
  ];
  preference.addEventListener("change", visibility);
  document.addEventListener("visibilitychange", visibility);
});
onBeforeUnmount(() => {
  settle();
  preference?.removeEventListener("change", visibility);
  document.removeEventListener("visibilitychange", visibility);
});
</script>

<template>
  <section
    class="connection-welcome"
    :class="{ 'connection-welcome--compact': compact }"
    :aria-labelledby="`${id}-heading`"
  >
    <div
      v-if="compact"
      class="resting-bend"
      aria-hidden="true"
      v-html="still"
    />
    <svg
      v-else
      ref="stage"
      class="connection-scene"
      viewBox="65 5 345 221"
      aria-hidden="true"
      focusable="false"
    >
      <path
        class="paper-pool"
        d="M107 163c-20-42 17-91 68-108 51-17 131-13 173 18 35 25 33 64 4 90-34 31-75 39-131 38-49-1-97-3-114-38Z"
      />
      <ellipse class="paper-shadow" cx="197" cy="202" rx="85" ry="7" />
      <g v-html="gesture" />
      <g class="speech-prop">
        <path
          class="line"
          d="M346 103c20 23 32 34 27 50-4 14-25 21-32 10-5-7 2-14 11-10 8 5 13 22 1 32"
        />
        <g transform="translate(351 186) rotate(28)">
          <path class="line" d="M-4 10v5m8-5v5" />
          <rect class="plug" x="-8" y="0" width="16" height="11" rx="3" />
        </g>
        <path
          class="bubble-depth"
          d="M309 45h65c11 0 19 8 19 19v23c0 11-8 19-19 19h-38l-19 14 2-14h-10c-11 0-19-8-19-19V64c0-11 8-19 19-19Z"
        />
        <path
          class="bubble"
          d="M305 40h65c11 0 19 8 19 19v23c0 11-8 19-19 19h-38l-19 14 2-14h-10c-11 0-19-8-19-19V59c0-11 8-19 19-19Z"
        />
        <path class="bubble-highlight" d="M300 50h25" />
      </g>
    </svg>
    <div class="welcome-copy">
      <h2 :id="`${id}-heading`">
        {{ compact ? t("chat.noConnection") : t("chat.connectionWelcome") }}
      </h2>
      <p v-if="!compact">{{ t("chat.connectionWelcomeDetail") }}</p>
    </div>
    <SituateButton ref="settings" type="button" @click="$emit('settings')">
      {{ t("chat.openAiSettings") }}
    </SituateButton>
  </section>
</template>

<style scoped>
.connection-welcome {
  display: grid;
  justify-items: center;
  align-content: safe center;
  flex: 1;
  min-height: 0;
  padding: var(--situate-space-6);
  gap: var(--situate-space-4);
  overflow: auto;
  text-align: center;
}
.connection-scene {
  display: block;
  inline-size: clamp(13rem, 53cqi, 22rem);
  max-inline-size: 100%;
  block-size: auto;
}
.paper-pool {
  fill: var(--situate-lilac);
}
.paper-shadow {
  fill: var(--situate-bend-depth);
  opacity: 0.09;
}
.speech-prop {
  transform-origin: 345px 95px;
  transform: rotate(4deg);
}
.line,
.bubble-highlight {
  fill: none;
  stroke-linecap: round;
  stroke-width: 2.5;
}
.line {
  stroke: var(--situate-bend-depth);
}
.plug {
  fill: var(--situate-bend-depth);
}
.bubble-depth {
  fill: var(--situate-peach);
}
.bubble {
  fill: var(--situate-surface);
  stroke: var(--situate-book-line);
  stroke-width: 1.4;
}
.bubble-highlight {
  stroke: var(--situate-peach);
}
.welcome-copy {
  display: grid;
  gap: var(--situate-space-2);
}
h2,
p {
  margin: 0;
}
h2 {
  font: 650 clamp(1.8rem, 5cqi, 2.65rem)/1.12 var(--situate-font-display);
  letter-spacing: -0.04em;
  text-wrap: balance;
}
.welcome-copy p {
  max-inline-size: 29rem;
  color: var(--situate-muted);
  line-height: 1.5;
  text-wrap: pretty;
}
.connection-welcome--compact {
  grid-template-columns: auto minmax(0, 1fr) auto;
  justify-items: start;
  align-items: center;
  gap: var(--situate-space-2) var(--situate-space-3);
  max-inline-size: 43rem;
  margin: var(--situate-space-2) auto 0;
  padding: var(--situate-space-2) var(--situate-space-3);
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  background: var(--situate-surface);
  text-align: start;
}
.connection-welcome--compact h2 {
  font-size: var(--situate-text-body);
  letter-spacing: normal;
  text-wrap: wrap;
}
.resting-bend {
  inline-size: 64px;
  block-size: 56px;
}
.resting-bend :deep(svg) {
  inline-size: 100%;
  block-size: 100%;
}
@container (max-width: 480px) {
  .connection-welcome--compact {
    grid-template-columns: auto minmax(0, 1fr);
  }
  .connection-welcome--compact > button {
    grid-column: 2;
  }
}
@media (max-height: 460px) {
  .connection-scene {
    inline-size: 13rem;
  }
  .connection-welcome:not(.connection-welcome--compact) {
    gap: var(--situate-space-3);
  }
}
</style>
