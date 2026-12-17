<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { SituateIcon } from "../ui";
import type { PlatformState } from "../workshop/platform/model";
import { copy, type Side, type Trip, type TripAction } from "./model";
import SourceChat from "./SourceChat.vue";
import LivePlan from "./LivePlan.vue";
import TablePlanner from "./TablePlanner.vue";
import ProjectDesk from "./ProjectDesk.vue";
import TravelBrief from "./TravelBrief.vue";

const props = defineProps<{ trip: Trip; environment: PlatformState }>();
const emit = defineEmits<{ action: [action: TripAction] }>();
const pages = {
  "duo-reference": { view: SourceChat, first: copy.chat, second: copy.source },
  "duo-work": { view: LivePlan, first: copy.chat, second: copy.work.plan },
  "duo-table": {
    view: TablePlanner,
    first: copy.date,
    second: copy.table.change,
  },
  "duo-desk": {
    view: ProjectDesk,
    first: copy.desk.tasks,
    second: copy.desk.notes,
  },
  "duo-collect": {
    view: TravelBrief,
    first: copy.collect.sources,
    second: copy.collect.brief,
  },
};
const page = computed(() => pages[props.trip.id]);
const sides = ["first", "second"] as const;
const spread = ref<HTMLElement>();
const fold = computed(() => {
  const env = props.environment;
  if (env.profile === "duo" && env.placement === "full") return env.pose;
  return undefined;
});
function activate(side: Side) {
  if (side !== props.trip.active) emit("action", { type: "focus", side });
}
watch(
  () => props.trip.active,
  () => {
    const panel = spread.value?.querySelector<HTMLElement>("section.current");
    if (
      panel &&
      !panel.contains(document.activeElement) &&
      panel.querySelector<HTMLElement>(".switch")?.offsetWidth
    ) {
      panel.querySelector("h1")?.focus({ preventScroll: true });
    }
  },
  { flush: "post" },
);
</script>

<template>
  <main class="trip-study">
    <div
      ref="spread"
      class="spread"
      :data-pose="fold"
      :data-split="
        environment.profile === 'duo' ? environment.placement : undefined
      "
    >
      <section
        v-for="side in sides"
        :key="side"
        :class="[side, { current: trip.active === side }]"
        :aria-label="page[side]"
        @focusin="activate(side)"
        @pointerdown="activate(side)"
      >
        <header>
          <h1 tabindex="-1">{{ page[side] }}</h1>
          <button
            type="button"
            class="switch"
            @click="activate(side === 'first' ? 'second' : 'first')"
          >
            <SituateIcon name="split" />{{
              side === "first" ? page.second : page.first
            }}
          </button>
        </header>
        <div class="page-body">
          <component
            :is="page.view"
            :trip="trip"
            :side="side"
            @action="emit('action', $event)"
          />
        </div>
      </section>
    </div>
  </main>
</template>

<style src="./trip.css"></style>
