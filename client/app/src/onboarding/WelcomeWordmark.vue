<script setup lang="ts">
import { computed } from "vue";
import { smoothStep } from "./welcome-timeline";
import { dotAt, trail } from "./wordmark-flight";

const props = defineProps<{ frame: number }>();
const dot = computed(() => dotAt(props.frame));
</script>

<template>
  <svg viewBox="-69.5 -64.5 304 171" aria-hidden="true" focusable="false">
    <path
      d="M19 15C8 9 2 18 10 22l7 3c9 5 0 13-10 7M31 15v18M45 7v19q0 10 10 6M39 15h15M66 15v12q0 8 8 8t8-8V15M108 24c0-13-19-13-19 1s19 13 19-1v10M122 7v19q0 10 10 6M116 15h15M142 24h15c0-14-20-14-20 0 0 11 11 13 19 7"
      fill="none"
      stroke="currentColor"
      stroke-width="5.7"
      stroke-linecap="round"
      stroke-linejoin="round"
      :opacity="smoothStep(frame / 18)"
      :transform="`translate(0 ${2.3 * (1 - smoothStep(frame / 23))})`"
    />
    <g
      v-if="frame < 138"
      stroke="var(--situate-tangerine)"
      stroke-width="0.82"
      stroke-linecap="round"
    >
      <path
        v-for="dash in trail"
        :key="dash.path"
        :d="dash.path"
        :opacity="dash.opacity(frame)"
      />
    </g>
    <path
      d="M27 2q10-2 8 7l-8 1Z"
      fill="var(--situate-tangerine)"
      :opacity="smoothStep(frame / 9)"
      :transform="`translate(${dot.x} ${dot.y}) rotate(${dot.rotation}) translate(-31 -6)`"
    />
  </svg>
</template>
