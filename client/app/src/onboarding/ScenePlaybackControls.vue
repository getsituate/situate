<script setup lang="ts">
import { t } from "@situate/localization";
import { SituateButton, SituateIconButton } from "@situate/ui";
import { musicMuted } from "./scene-audio";

defineProps<{ paused: boolean; pauseLabel: string; finale?: boolean }>();
defineEmits<{ toggle: [] }>();
</script>

<template>
  <SituateIconButton
    class="music-toggle"
    :class="{ finale }"
    :label="t(musicMuted ? 'onboarding.music.unmute' : 'onboarding.music.mute')"
    @click="musicMuted = !musicMuted"
  >
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.7"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M3 9h4l5-4v14l-5-4H3Z" />
      <path v-if="musicMuted" d="m16 9.5 5 5m0-5-5 5" />
      <path v-else d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9.2 9.2 0 0 1 0 13" />
    </svg>
  </SituateIconButton>
  <SituateButton
    variant="secondary"
    class="motion-toggle"
    :class="{ finale }"
    :aria-label="pauseLabel"
    :aria-pressed="paused"
    @click="$emit('toggle')"
  >
    <svg viewBox="0 0 20 20" aria-hidden="true" focusable="false">
      <path v-if="paused" d="m7 4 9 6-9 6Z" />
      <path v-else d="M6 4h3v12H6Zm6 0h3v12h-3Z" />
    </svg>
    <span>{{ pauseLabel }}</span>
  </SituateButton>
</template>

<style scoped>
.music-toggle.situate-icon-button {
  border-radius: var(--situate-radius-pill);
  border: var(--situate-stroke-divider) solid var(--situate-control-line);
  background: var(--situate-paper);
  color: var(--situate-ink);
  padding: 0;
}
.music-toggle.situate-icon-button:hover {
  background: var(--situate-accent-soft, var(--situate-lilac));
}
.music-toggle svg {
  width: 20px;
  height: 20px;
}
.music-toggle.finale {
  flex-basis: 50px;
  height: 50px;
  background: var(--situate-surface);
}
.motion-toggle {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: var(--situate-space-2);
}
.motion-toggle:not(.finale) {
  color: var(--situate-ink);
  min-height: var(--situate-target-min);
  padding: var(--situate-space-2-5) var(--situate-space-4);
  background: var(--situate-paper);
  font: 500 var(--situate-text-caption) var(--situate-font-body);
}
.motion-toggle:not(.finale):hover {
  background: var(--situate-surface);
}
.motion-toggle svg {
  width: 16px;
  height: 16px;
  fill: currentColor;
}
@media (min-width: 481px) {
  .motion-toggle.finale svg {
    display: none;
  }
}
@media (max-width: 480px) {
  .motion-toggle span {
    display: none;
  }
  .motion-toggle.situate-button,
  .music-toggle.finale {
    flex: 0 0 var(--situate-target-min);
    height: var(--situate-target-min);
    min-height: var(--situate-target-min);
    padding: 0;
  }
}
</style>
