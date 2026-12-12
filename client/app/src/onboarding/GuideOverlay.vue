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
import SituateTopLayer from "@situate/ui/components/SituateTopLayer";
import { placeGuide, visibleSpotlight } from "./guide-placement";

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
const safeArea = ref<HTMLElement>();
const panel = ref<HTMLElement>();
const heading = ref<HTMLElement>();
const anchor = shallowRef<{ node: HTMLElement; choice: GuideAnchor }>();
const target = computed(() => anchor.value?.node);
const choice = computed(() => anchor.value?.choice);
// A modal drawer makes even top-layer popovers outside it inert.
const host = computed(
  () => target.value?.closest<HTMLElement>("dialog[open]") ?? props.scope,
);
const title = computed(() => choice.value?.title ?? props.step.title);
const text = computed(() => choice.value?.text ?? props.step.text);
const scene = shallowRef<ReturnType<typeof measurePanel>>();

function visibleAnchor() {
  for (const choice of props.step.anchors) {
    for (const node of props.scope.querySelectorAll<HTMLElement>(
      choice.selector,
    )) {
      if (node.getClientRects().length && !node.closest("dialog:not([open])"))
        return { choice, node };
    }
  }
}

function measurePanel(area: HTMLElement, element: HTMLElement) {
  const safe = area.getBoundingClientRect();
  const view = window.visualViewport;
  const x = view?.offsetLeft ?? 0;
  const y = view?.offsetTop ?? 0;
  const bounds = {
    left: Math.max(safe.left, x),
    top: Math.max(safe.top, y),
    right: Math.min(safe.right, x + (view?.width ?? window.innerWidth)),
    bottom: Math.min(safe.bottom, y + (view?.height ?? window.innerHeight)),
  };
  const width = Math.max(1, Math.min(336, bounds.right - bounds.left - 24));
  element.style.width = `${width}px`;
  const hole = visibleSpotlight(
    bounds,
    target.value?.getBoundingClientRect(),
    choice.value?.padding,
  );
  const size = { width, height: element.scrollHeight + 2 };
  return {
    ...placeGuide(bounds, hole, size, !!props.step.action),
    width,
    hole,
  };
}

let frame = 0;
function schedule() {
  if (frame) return;
  frame = requestAnimationFrame(() => {
    frame = 0;
    const next = visibleAnchor();
    if (next?.node !== target.value || next?.choice !== choice.value)
      anchor.value = next;
    if (safeArea.value && panel.value)
      scene.value = measurePanel(safeArea.value, panel.value);
  });
}

watch(() => props.step, schedule, { flush: "post" });
watch(
  [target, panel],
  ([node, element], _, cleanup) => {
    const resize = new ResizeObserver(schedule);
    if (node) resize.observe(node);
    if (element) resize.observe(element);
    cleanup(() => resize.disconnect());
    if (safeArea.value && element)
      scene.value = measurePanel(safeArea.value, element);
    schedule();
  },
  { flush: "post" },
);

watch(
  [target, host, () => props.step.id, panel],
  ([node], _, cleanup) => {
    if (!node || props.step.action) {
      const step = props.step.id;
      void nextTick(() => {
        if (props.step.id === step && (props.step.action || !target.value))
          heading.value?.focus({ preventScroll: true });
      });
      return;
    }
    const description = node.getAttribute("aria-describedby");
    node.setAttribute(
      "aria-describedby",
      description ? `${description} ${helpId}` : helpId,
    );
    node.scrollIntoView({ block: "nearest", inline: "nearest" });
    node.focus({ preventScroll: true });
    cleanup(() => {
      if (description === null) node.removeAttribute("aria-describedby");
      else node.setAttribute("aria-describedby", description);
    });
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
    return;
  }
  if (event.key !== "Tab" || !panel.value) return;
  const controls = Array.from(
    panel.value.querySelectorAll<HTMLElement>("button:enabled"),
  );
  const node = target.value;
  if (node && !props.step.action && !node.matches(":disabled"))
    controls.unshift(node);
  if (!controls.length) return;
  const index = controls.findIndex(
    (control) => control === document.activeElement,
  );
  const next = event.shiftKey
    ? (index <= 0 ? controls.length : index) - 1
    : (index + 1) % controls.length;
  event.preventDefault();
  controls[next]?.focus();
}

const listeners = new AbortController();
const changes = new MutationObserver(schedule);
onMounted(() => {
  const { signal } = listeners;
  changes.observe(props.scope, {
    subtree: true,
    childList: true,
    attributeFilter: ["open", "hidden"],
  });
  window.addEventListener("scroll", schedule, { capture: true, signal });
  window.addEventListener("resize", schedule, { signal });
  window.visualViewport?.addEventListener("resize", schedule, { signal });
  window.visualViewport?.addEventListener("scroll", schedule, { signal });
  document.addEventListener("keydown", keydown, { capture: true, signal });
  anchor.value = visibleAnchor();
  schedule();
});
onUnmounted(() => {
  listeners.abort();
  changes.disconnect();
  cancelAnimationFrame(frame);
});
</script>

<template>
  <SituateTopLayer :host="host" class="guide-overlay">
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
  </SituateTopLayer>
</template>

<style scoped>
:global(.guide-overlay) {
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
