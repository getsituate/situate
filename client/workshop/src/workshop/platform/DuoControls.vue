<script setup lang="ts">
import copy from "../../localization/en.duo.json";
import {
  placements,
  poseButtons,
  shortcuts,
  supportsSplit,
  type DuoAction,
  type Placement,
  type Pose,
} from "./duo";

defineProps<{ pose: Pose; placement: Placement }>();
const emit = defineEmits<{ change: [action: DuoAction] }>();

const icons = {
  closed: "M10 3h12v18H10z",
  open: "M4 4h24v16H4z",
  portrait: "M9 2h14v20H9z",
  book: "M3 4l13 3 13-3v14l-13 3-13-3zM16 7v14",
  seated: "M7 3h18v11H7zM7 14l-4 6h26l-4-6",
  tent: "M3 20 9 4h14l6 16H15L9 4",
};
</script>

<template>
  <div class="duo-controls">
    <div class="heading">
      <strong>{{ copy.pose }}</strong>
      <button
        type="button"
        class="rotate"
        :aria-keyshortcuts="'Control+Shift+' + shortcuts.indexOf('rotate')"
        @click="emit('change', 'rotate')"
      >
        {{ copy.rotate }}
        <kbd aria-hidden="true">{{ shortcuts.indexOf("rotate") }}</kbd>
      </button>
    </div>
    <div class="choices" role="group" :aria-label="copy.pose">
      <button
        v-for="item in poseButtons"
        :key="item"
        type="button"
        :aria-pressed="
          pose === item || (item === 'closed' && pose === 'sideways')
        "
        :aria-keyshortcuts="'Control+Shift+' + shortcuts.indexOf(item)"
        @click="emit('change', item)"
      >
        <svg
          viewBox="0 0 32 24"
          width="32"
          height="24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.6"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path :d="icons[item]" />
        </svg>
        <span>{{
          item === "closed" && pose === "sideways" ? copy.sideways : copy[item]
        }}</span>
        <kbd aria-hidden="true">{{ shortcuts.indexOf(item) }}</kbd>
      </button>
    </div>
    <template v-if="supportsSplit(pose)">
      <strong>{{ copy.split }}</strong>
      <div class="choices" role="group" :aria-label="copy.split">
        <button
          v-for="item in placements"
          :key="item"
          type="button"
          :aria-pressed="placement === item"
          :aria-keyshortcuts="'Control+Shift+' + shortcuts.indexOf(item)"
          @click="emit('change', item)"
        >
          {{ copy[item] }}
          <kbd aria-hidden="true">{{ shortcuts.indexOf(item) }}</kbd>
        </button>
      </div>
    </template>
    <p>{{ copy.help }}</p>
  </div>
</template>

<style scoped>
.duo-controls {
  font-size: 14px;
  margin-top: 12px;
}
.heading {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.choices {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 6px;
  margin: 6px 0 16px;
}
button {
  background: var(--situate-surface);
  border: 1px solid var(--situate-line);
  border-radius: 10px;
  min-height: 44px;
  padding: 8px 4px;
  cursor: pointer;
  font-size: 13px;
  font-weight: 550;
  overflow-wrap: anywhere;
}
button:hover {
  border-color: var(--situate-violet);
}
button[aria-pressed="true"] {
  border-color: var(--situate-violet-deep);
  color: var(--situate-violet-deep);
  background: color-mix(
    in srgb,
    var(--situate-violet) 9%,
    var(--situate-surface)
  );
  box-shadow: inset 0 0 0 1px currentColor;
}
button:focus-visible {
  outline: var(--situate-stroke-focus) solid var(--situate-violet-deep);
  outline-offset: var(--situate-focus-offset);
}
.rotate {
  color: var(--situate-violet-deep);
  background: transparent;
  border-color: transparent;
}
svg {
  display: block;
  margin: 0 auto 5px;
}
kbd {
  font: inherit;
  font-size: 11px;
  margin-left: 3px;
  border: 1px solid var(--situate-line);
  border-radius: 4px;
  padding: 0 3px;
}
p {
  font-size: 13px;
  line-height: 1.5;
  margin: 0;
}
</style>
