<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, provide, ref } from "vue";
import { selectEnvironment } from "../../ui/select-context";
import {
  contentEnvelope,
  profileFor,
  targetSize,
  type PlatformState,
  type ViewSize,
} from "./model";
import { foldRegion } from "./duo";
import DuoNavigation from "./DuoNavigation.vue";

const props = defineProps<{ state: PlatformState }>();
const emit = defineEmits<{ contentSize: [size: ViewSize] }>();
const surface = ref<HTMLElement>();
const content = ref<HTMLElement>();
provide(selectEnvironment, {
  popupTarget: surface,
  popupBoundary: content,
  mobile: computed(() => profileFor(props.state.profile).mobile),
});
const size = ref<ViewSize>();
const envelope = computed(() => contentEnvelope(props.state, size.value));
const fold = computed(() =>
  foldRegion(
    props.state,
    size.value ?? targetSize(props.state),
    envelope.value,
  ),
);
let observer: ResizeObserver | undefined;
onMounted(() => {
  observer = new ResizeObserver((entries) => {
    for (const {
      target,
      contentRect: { width, height },
    } of entries) {
      if (target === content.value) {
        if (props.state.profile === "duo")
          emit("contentSize", { width, height });
      } else {
        size.value = { width, height };
      }
    }
  });
  observer.observe(surface.value!);
  observer.observe(content.value!);
});
onBeforeUnmount(() => observer?.disconnect());
</script>

<template>
  <div
    ref="surface"
    class="preview-environment"
    :class="{ duo: state.profile === 'duo' }"
  >
    <template v-if="state.profile === 'duo' && state.showPlaceholders">
      <div
        v-if="envelope.top"
        class="duo-status"
        aria-hidden="true"
        inert
        :style="{ height: `${envelope.top}px` }"
      >
        <span></span><span></span><span></span>
      </div>
      <DuoNavigation
        v-if="envelope.left || envelope.right"
        :data-pose="state.pose"
        :style="{
          left: envelope.left ? '0' : undefined,
          right: envelope.right ? '0' : undefined,
          width: `${envelope.left + envelope.right}px`,
          height: `${envelope.height}px`,
        }"
      />
      <div
        v-if="envelope.bottom"
        class="duo-gesture"
        aria-hidden="true"
        inert
        :style="{ height: `${envelope.bottom}px` }"
      />
    </template>
    <div
      ref="content"
      class="environment-content"
      :style="{
        left: `${envelope.left}px`,
        right: `${envelope.right}px`,
        top: `${envelope.top}px`,
        '--app-content-left': `${envelope.left}px`,
        '--app-content-width': `${envelope.width}px`,
        '--app-fold-left': `${fold?.left ?? 0}px`,
        '--app-fold-top': `${fold?.top ?? 0}px`,
        '--app-fold-width': `${fold?.width ?? 0}px`,
        '--app-fold-height': `${fold?.height ?? 0}px`,
        bottom: `${envelope.bottom + envelope.keyboard}px`,
        '--app-content-height': `${envelope.height}px`,
        '--app-content-top': `calc(var(--app-viewport-top, 0px) + ${envelope.top}px)`,
      }"
    >
      <slot :envelope="envelope" :fold="fold" />
      <div
        v-if="fold"
        aria-hidden="true"
        class="fold"
        :class="{
          horizontal: state.profile === 'duo' && state.pose === 'seated',
        }"
      />
    </div>
  </div>
</template>

<style scoped>
.preview-environment {
  position: relative;
  width: 100%;
  height: 100%;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
  background: var(--situate-surface);
}
.duo {
  background: var(--situate-paper);
}
.duo-status,
.duo-gesture {
  position: absolute;
  inset-inline: 0;
  display: flex;
  align-items: center;
  overflow: hidden;
  pointer-events: none;
  color: color-mix(in srgb, var(--situate-muted) 50%, transparent);
}
.duo-status {
  top: 0;
  gap: 6px;
  padding-inline: min(6%, 36px);
}
.duo-status span,
.duo-gesture::before {
  background: currentColor;
  border-radius: 100px;
}
.duo-status span {
  width: 14px;
  height: 12px;
}
.duo-status span:first-child {
  width: 42px;
  margin-right: auto;
}
.duo-status span:last-child {
  width: 26px;
}
.duo-gesture {
  bottom: 0;
  justify-content: center;
}
.duo-gesture::before {
  content: "";
  width: min(34%, 136px);
  height: 5px;
}
.duo .environment-content {
  background: var(--situate-surface);
}
/* Modal dialogs use the host viewport as their containing block. */
.duo .environment-content :deep(dialog.navigation-drawer) {
  left: var(--app-content-left);
  max-width: var(--app-content-width);
}
.fold {
  position: absolute;
  pointer-events: none;
  z-index: 1000;
  top: var(--app-fold-top);
  left: var(--app-fold-left);
  width: var(--app-fold-width);
  height: var(--app-fold-height);
  background: linear-gradient(
    var(--fold-direction, to right),
    transparent,
    rgb(48 32 62 / 12%) 48%,
    rgb(255 255 255 / 18%) 62%,
    transparent
  );
}
.fold.horizontal {
  --fold-direction: to bottom;
}
.duo
  .environment-content
  :deep(dialog:not(.navigation-drawer):not(.menu):not(.situate-select-popup)) {
  left: var(--app-content-left);
  right: calc(100% - var(--app-content-left) - var(--app-content-width));
  max-width: min(var(--app-content-width), 100%);
}
.environment-content {
  position: absolute;
  left: 0;
  right: 0;
  min-width: 0;
  min-height: 0;
  contain: layout;
  --app-safe-area-top: 0px;
  --app-safe-area-right: 0px;
  --app-safe-area-bottom: 0px;
  --app-safe-area-left: 0px;
}
.environment-content
  :deep(dialog:not(.navigation-drawer):not(.menu):not(.situate-select-popup)) {
  position: fixed;
  top: calc(var(--app-content-top) + var(--app-content-height) / 2);
  bottom: auto;
  margin-block: 0;
  max-height: max(
    0px,
    calc(var(--app-content-height) - var(--dialog-block-inset, 24px))
  );
  transform: translateY(-50%);
}
</style>
