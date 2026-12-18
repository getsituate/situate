<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useId, watch } from "vue";
import ShortcutHint from "./ShortcutHint.vue";
import { popupBounds } from "./popup-bounds";
import { themePopupHost } from "./theme-popup-host";

defineOptions({ inheritAttrs: false });
const props = withDefaults(
  defineProps<{
    text: string;
    disabled?: boolean;
    anchor?: HTMLElement;
    shortcutLabel?: string;
  }>(),
  { disabled: false },
);
const emit = defineEmits<{ describe: [id: string | undefined] }>();
const id = useId();
const element = ref<HTMLElement>();
const visible = ref(false);
const popupHost = computed(() => {
  const anchor = props.anchor ?? activeAnchor.value;
  return anchor?.closest("dialog") ?? themePopupHost(anchor) ?? "body";
});
watch(visible, (value) => emit("describe", value ? id : undefined));
const activeAnchor = ref<HTMLElement>();
let timer: ReturnType<typeof setTimeout> | undefined;
let observer: ResizeObserver | undefined;
let pointerInside = false;
let focused = false;
function clearTimer() {
  if (timer !== undefined) clearTimeout(timer);
  timer = undefined;
}
function position() {
  const popup = element.value;
  if (!popup || !activeAnchor.value) return;
  const rect = activeAnchor.value.getBoundingClientRect();
  const { left, top, right, bottom } = popupBounds(popup);
  popup.style.maxWidth = `${Math.max(0, Math.min(280, right - left))}px`;
  popup.style.maxHeight = `${Math.max(0, bottom - top)}px`;
  const size = popup.getBoundingClientRect();
  popup.style.left = `${Math.max(left, Math.min(right - size.width, rect.left + (rect.width - size.width) / 2))}px`;
  const above = rect.top - size.height - 6;
  popup.style.top = `${Math.max(top, Math.min(bottom - size.height, above >= top ? above : rect.bottom + 6))}px`;
}
function hide() {
  clearTimer();
  visible.value = false;
  observer?.disconnect();
  observer = undefined;
  document.removeEventListener("pointerdown", dismissOnPress, true);
  document.removeEventListener("keydown", keydown, true);
  document.removeEventListener("scroll", scrolled, true);
  window.removeEventListener("resize", hide);
  window.visualViewport?.removeEventListener("resize", viewportChanged);
  window.visualViewport?.removeEventListener("scroll", viewportChanged);
}
function scrolled(event: Event) {
  if (event.target instanceof Node && element.value?.contains(event.target))
    return;
  viewportChanged();
}
function viewportChanged() {
  if (!focused || !activeAnchor.value || !element.value) {
    hide();
    return;
  }
  const rect = activeAnchor.value.getBoundingClientRect();
  const bounds = popupBounds(element.value);
  if (
    rect.bottom < bounds.top ||
    rect.top > bounds.bottom ||
    rect.right < bounds.left ||
    rect.left > bounds.right
  )
    hide();
  else position();
}
function keydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    hide();
  }
}
function dismissOnPress() {
  focused = false;
  hide();
}
function scheduleShow() {
  if (props.disabled || !props.text) return;
  clearTimer();
  document.addEventListener("pointerdown", dismissOnPress, true);
  timer = setTimeout(() => {
    void show();
  }, 450);
}
async function show() {
  clearTimer();
  visible.value = true;
  await nextTick();
  if (!visible.value) return;
  element.value?.showPopover?.();
  position();
  if (typeof ResizeObserver !== "undefined") {
    observer?.disconnect();
    observer = new ResizeObserver(position);
    if (element.value) observer.observe(element.value);
    if (activeAnchor.value) observer.observe(activeAnchor.value);
  }
  document.addEventListener("keydown", keydown, true);
  document.addEventListener("scroll", scrolled, true);
  window.addEventListener("resize", hide);
  window.visualViewport?.addEventListener("resize", viewportChanged);
  window.visualViewport?.addEventListener("scroll", viewportChanged);
}
function enter(event: PointerEvent) {
  if (
    (event.pointerType !== "mouse" && event.pointerType !== "pen") ||
    !window.matchMedia("(any-hover: hover)").matches
  )
    return;
  activeAnchor.value = event.currentTarget as HTMLElement;
  pointerInside = true;
  scheduleShow();
}
function leave() {
  pointerInside = false;
  clearTimer();
  if (!focused) timer = setTimeout(hide, 120);
}
function leaveTooltip(event: PointerEvent) {
  if (focused || pointerInside) return;
  if (
    event.relatedTarget instanceof Node &&
    activeAnchor.value?.contains(event.relatedTarget)
  )
    return;
  hide();
}
function focus(event: FocusEvent) {
  activeAnchor.value = event.currentTarget as HTMLElement;
  // A tap can move focus to a different control, including into a dialog.
  focused =
    activeAnchor.value.ownerDocument.documentElement.dataset.inputModality !==
      "pointer" && activeAnchor.value.matches(":focus-visible");
  if (focused) scheduleShow();
}
function blur() {
  focused = false;
  if (!pointerInside) hide();
}
const triggerAttrs = computed(() => ({
  "aria-describedby": visible.value ? id : undefined,
  onPointerenter: enter,
  onPointerleave: leave,
  onClick: hide,
  onFocus: focus,
  onBlur: blur,
}));
let detachAnchor: (() => void) | undefined;
watch(
  () => props.anchor,
  (node) => {
    detachAnchor?.();
    hide();
    if (!node) return;
    const listeners: [string, EventListener][] = [
      ["pointerenter", (event) => enter(event as PointerEvent)],
      ["pointerleave", leave],
      ["focus", (event) => focus(event as FocusEvent)],
      ["blur", blur],
      ["click", hide],
    ];
    for (const [name, handler] of listeners)
      node.addEventListener(name, handler);
    detachAnchor = () => {
      for (const [name, handler] of listeners)
        node.removeEventListener(name, handler);
    };
  },
  { immediate: true },
);
watch(() => [props.disabled, props.text], hide);
onBeforeUnmount(() => {
  detachAnchor?.();
  hide();
  emit("describe", undefined);
});
</script>

<template>
  <slot :trigger-attrs="triggerAttrs" />
  <Teleport :to="popupHost">
    <span
      v-if="visible"
      :id="id"
      ref="element"
      role="tooltip"
      popover="manual"
      class="situate-tooltip"
      :class="{ 'situate-tooltip--with-shortcut': shortcutLabel }"
      @pointerenter="clearTimer"
      @pointerleave="leaveTooltip"
    >
      <span v-if="shortcutLabel">{{ text }}</span>
      <ShortcutHint v-if="shortcutLabel" :label="shortcutLabel" />
      <template v-else>{{ text }}</template>
    </span>
  </Teleport>
</template>

<style scoped>
.situate-tooltip {
  position: fixed;
  inset: auto;
  margin: 0;
  box-sizing: border-box;
  width: max-content;
  overflow: auto;
  overscroll-behavior: contain;
  padding: var(--situate-space-2) var(--situate-space-3);
  border: 1px solid transparent;
  border-radius: var(--situate-radius-control);
  background: var(--situate-ink);
  color: var(--situate-surface);
  font-family: var(--situate-font-body);
  font-size: var(--situate-text-caption);
  font-weight: 400;
  line-height: 1.5;
  overflow-wrap: anywhere;
  white-space: pre-line;
  text-align: start;
  z-index: 100;
}
.situate-tooltip--with-shortcut {
  display: flex;
  align-items: center;
  gap: var(--situate-space-3);
}
@media (forced-colors: active) {
  .situate-tooltip {
    border-color: CanvasText;
  }
}
</style>
