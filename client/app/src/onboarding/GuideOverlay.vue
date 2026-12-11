<script setup lang="ts">
import {
  computed,
  nextTick,
  onMounted,
  onUnmounted,
  ref,
  shallowRef,
  useId,
  watch,
} from "vue";
import { SituateButton, SituateIconButton } from "@situate/ui";
import { placeGuide, spotlight, type Rectangle } from "./guide-placement";

export interface GuideAnchor {
  selector: string;
  padding?: number;
  title?: string;
  text?: string;
}

export interface GuideStep {
  id: string;
  anchors: readonly GuideAnchor[];
  title: string;
  text: string;
  progress?: string;
  action?: string;
}

const props = defineProps<{
  scope: HTMLElement;
  step: GuideStep;
  closeLabel: string;
  busy?: boolean;
}>();
const emit = defineEmits<{ close: []; advance: [] }>();
const titleId = useId();
const helpId = useId();
const root = ref<HTMLElement>();
const safeArea = ref<HTMLElement>();
const panel = ref<HTMLElement>();
const heading = ref<HTMLElement>();
const target = shallowRef<HTMLElement>();
const choice = shallowRef<GuideAnchor>();
// A modal drawer makes even top-layer popovers outside it inert.
const host = computed(
  () => target.value?.closest<HTMLElement>("dialog[open]") ?? props.scope,
);
const title = computed(() => choice.value?.title ?? props.step.title);
const text = computed(() => choice.value?.text ?? props.step.text);
const scene = shallowRef<{
  hole: Rectangle | null;
  x: number;
  y: number;
  width: number;
  maxHeight: number;
}>();
let frame = 0;
let resize: ResizeObserver;
let changes: MutationObserver;

function findAnchor() {
  for (const candidate of props.step.anchors) {
    const element = Array.from(
      props.scope.querySelectorAll<HTMLElement>(candidate.selector),
    ).find(
      (node) =>
        !!node.getClientRects().length && !node.closest("dialog:not([open])"),
    );
    if (element) {
      choice.value = candidate;
      target.value = element;
      return;
    }
  }
  choice.value = undefined;
  target.value = undefined;
}

function layout() {
  if (!root.value || !safeArea.value || !panel.value) return;
  if (!root.value.matches(":popover-open")) root.value.showPopover();
  const safe = safeArea.value.getBoundingClientRect();
  const view = window.visualViewport;
  const bounds = {
    left: Math.max(safe.left, view?.offsetLeft ?? 0),
    top: Math.max(safe.top, view?.offsetTop ?? 0),
    right: Math.min(
      safe.right,
      (view?.offsetLeft ?? 0) + (view?.width ?? window.innerWidth),
    ),
    bottom: Math.min(
      safe.bottom,
      (view?.offsetTop ?? 0) + (view?.height ?? window.innerHeight),
    ),
  };
  const width = Math.max(1, Math.min(336, bounds.right - bounds.left - 24));
  panel.value.style.width = `${width}px`;
  const rect = target.value?.getBoundingClientRect();
  const hole =
    rect &&
    rect.right > bounds.left &&
    rect.left < bounds.right &&
    rect.bottom > bounds.top &&
    rect.top < bounds.bottom
      ? spotlight(bounds, rect, choice.value?.padding)
      : null;
  const placement = placeGuide(
    bounds,
    hole,
    { width, height: panel.value.scrollHeight + 2 },
    !!props.step.action,
  );
  scene.value = { ...placement, width, hole };
}

function schedule() {
  if (!frame)
    frame = requestAnimationFrame(() => {
      frame = 0;
      findAnchor();
      layout();
    });
}

watch(() => props.step, schedule, { flush: "post" });
watch(
  [target, host, () => props.step.id, panel],
  (_next, _previous, cleanup) => {
    const anchor = target.value;
    resize?.disconnect();
    if (panel.value) resize?.observe(panel.value);
    if (anchor) resize?.observe(anchor);
    layout();
    if (anchor && !props.step.action) {
      const description = anchor.getAttribute("aria-describedby");
      anchor.setAttribute(
        "aria-describedby",
        [description, helpId].filter(Boolean).join(" "),
      );
      anchor.scrollIntoView({ block: "nearest", inline: "nearest" });
      anchor.focus({ preventScroll: true });
      cleanup(() => {
        if (description === null) anchor.removeAttribute("aria-describedby");
        else anchor.setAttribute("aria-describedby", description);
      });
    } else {
      const step = props.step.id;
      void nextTick(() => {
        if (props.step.id === step && (props.step.action || !target.value))
          heading.value?.focus({ preventScroll: true });
      });
    }
    schedule();
  },
  { flush: "post" },
);

const aperture = computed(() => {
  const hole = scene.value?.hole;
  if (!hole) return "";
  const { left, top, right, bottom } = hole;
  const radius = Math.min(9, (bottom - top) / 2, (right - left) / 2);
  return `M${left + radius} ${top} H${right - radius} Q${right} ${top} ${right} ${top + radius} V${bottom - radius} Q${right} ${bottom} ${right - radius} ${bottom} H${left + radius} Q${left} ${bottom} ${left} ${bottom - radius} V${top + radius} Q${left} ${top} ${left + radius} ${top} Z`;
});
const mask = computed(() =>
  scene.value
    ? `M0 0 H${window.innerWidth} V${window.innerHeight} H0 Z ${aperture.value}`
    : "",
);

function keydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    emit("close");
  } else if (event.key === "Tab" && panel.value) {
    const buttons = Array.from(
      panel.value.querySelectorAll<HTMLElement>("button:not([disabled])"),
    );
    const controls =
      target.value && !props.step.action && !target.value.matches(":disabled")
        ? [target.value, ...buttons]
        : buttons;
    if (!controls.length) return;
    const index = controls.indexOf(document.activeElement as HTMLElement);
    const next =
      index < 0
        ? event.shiftKey
          ? controls.length - 1
          : 0
        : (index + (event.shiftKey ? -1 : 1) + controls.length) %
          controls.length;
    event.preventDefault();
    controls[next]?.focus();
  }
}

onMounted(() => {
  resize = new ResizeObserver(schedule);
  changes = new MutationObserver(schedule);
  changes.observe(props.scope, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["open", "hidden"],
  });
  window.addEventListener("scroll", schedule, true);
  window.addEventListener("resize", schedule);
  window.visualViewport?.addEventListener("resize", schedule);
  window.visualViewport?.addEventListener("scroll", schedule);
  document.addEventListener("keydown", keydown, true);
  findAnchor();
  schedule();
});
onUnmounted(() => {
  cancelAnimationFrame(frame);
  changes.disconnect();
  resize.disconnect();
  window.removeEventListener("scroll", schedule, true);
  window.removeEventListener("resize", schedule);
  window.visualViewport?.removeEventListener("resize", schedule);
  window.visualViewport?.removeEventListener("scroll", schedule);
  document.removeEventListener("keydown", keydown, true);
});
</script>

<template>
  <Teleport :to="host">
    <div ref="root" class="guide-overlay" popover="manual">
      <div ref="safeArea" class="guide-safe-area" aria-hidden="true" />
      <svg
        v-if="scene"
        class="guide-veil"
        aria-hidden="true"
        @pointerdown.prevent
        @click.stop
      >
        <rect
          v-if="step.action && scene.hole"
          width="100%"
          height="100%"
          fill="transparent"
        />
        <path class="guide-mask" :d="mask" fill-rule="evenodd" />
        <path
          class="guide-ring"
          :class="{ 'guide-ring-action': !step.action }"
          :d="aperture"
        />
        <path
          v-if="!step.action && scene.hole"
          :key="`${step.id}:${choice?.selector}`"
          class="guide-cue"
          :d="aperture"
        />
      </svg>
      <section
        ref="panel"
        class="guide-panel"
        :aria-labelledby="titleId"
        :style="
          scene
            ? {
                left: `${scene.x}px`,
                top: `${scene.y}px`,
                width: `${scene.width}px`,
                maxHeight: `${scene.maxHeight}px`,
              }
            : { visibility: 'hidden' }
        "
      >
        <header>
          <h2
            :id="titleId"
            ref="heading"
            tabindex="-1"
            :aria-describedby="helpId"
          >
            {{ title }}
          </h2>
          <SituateIconButton
            icon="close"
            :label="closeLabel"
            @click="$emit('close')"
          />
        </header>
        <p :id="helpId">{{ text }}</p>
        <footer v-if="step.progress || step.action">
          <span v-if="step.progress">{{ step.progress }}</span>
          <SituateButton
            v-if="step.action"
            variant="secondary"
            size="small"
            :busy="busy"
            @click="$emit('advance')"
            >{{ step.action }}</SituateButton
          >
        </footer>
      </section>
    </div>
  </Teleport>
</template>

<style scoped>
.guide-overlay {
  position: fixed;
  inset: 0;
  width: 100%;
  height: 100%;
  max-width: none;
  max-height: none;
  margin: 0;
  padding: 0;
  border: 0;
  overflow: clip;
  background: transparent;
  color: var(--situate-ink);
  pointer-events: none;
}
.guide-safe-area {
  position: absolute;
  top: var(--app-safe-area-top, env(safe-area-inset-top, 0px));
  right: var(--app-safe-area-right, env(safe-area-inset-right, 0px));
  bottom: var(--app-safe-area-bottom, env(safe-area-inset-bottom, 0px));
  left: var(--app-safe-area-left, env(safe-area-inset-left, 0px));
}
.guide-veil {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
}
.guide-veil rect,
.guide-mask {
  pointer-events: fill;
}
.guide-mask {
  fill: color-mix(in srgb, var(--situate-ink) 32%, transparent);
}
.guide-ring {
  fill: none;
  stroke: var(--situate-surface);
  stroke-width: 1.5px;
}
.guide-ring-action,
.guide-cue {
  stroke: var(--situate-accent-strong, var(--situate-violet-deep));
  stroke-width: 1.5px;
}
.guide-cue {
  fill: none;
  opacity: 0;
  transform-box: fill-box;
  transform-origin: center;
}
@media (prefers-reduced-motion: no-preference) {
  .guide-cue {
    animation: guide-cue 620ms ease-out 180ms 2;
  }
}
@keyframes guide-cue {
  0% {
    opacity: 0;
    transform: scale(1);
  }
  20% {
    opacity: 0.62;
  }
  100% {
    opacity: 0;
    transform: scale(1.035, 1.12);
  }
}
.guide-panel {
  position: absolute;
  box-sizing: border-box;
  padding: var(--situate-space-4);
  overflow: auto;
  overscroll-behavior: contain;
  background: var(--situate-surface);
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-control);
  box-shadow: 0 6px 24px color-mix(in srgb, var(--situate-ink) 16%, transparent);
  font-family: var(--situate-font-body);
  pointer-events: auto;
}
header {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--situate-space-2);
  margin-block-start: calc(-1 * var(--situate-space-2));
  margin-inline-end: calc(-1 * var(--situate-space-2));
}
h2,
p {
  margin: 0;
}
h2 {
  font-size: var(--situate-text-body);
  font-weight: var(--situate-weight-heading);
  line-height: 1.35;
  overflow-wrap: anywhere;
  text-wrap: balance;
}
h2:focus {
  outline: none;
}
p {
  font-size: var(--situate-text-small);
  line-height: 1.5;
  text-wrap: pretty;
}
footer {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  column-gap: var(--situate-space-3);
  row-gap: var(--situate-space-2);
  margin-block-start: var(--situate-space-3);
  color: var(--situate-muted);
  font-size: var(--situate-text-small);
  font-variant-numeric: tabular-nums;
}
footer button {
  margin-inline-start: auto;
}
</style>
