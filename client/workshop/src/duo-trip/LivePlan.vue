<script setup lang="ts">
import { useId } from "vue";
import { SituateButton, SituateIcon, SituateTextarea } from "../ui";
import {
  copy,
  workSteps,
  type Side,
  type Trip,
  type TripAction,
} from "./model";
import ScheduleList from "./ScheduleList.vue";
import bend from "../brand/bend/svg/rest-welcome.svg";
defineProps<{ trip: Trip; side: Side }>();
const emit = defineEmits<{ action: [action: TripAction] }>();
const noteId = useId();
const c = copy.work;
</script>

<template>
  <template v-if="side === 'first'">
    <p class="request">{{ c.request }}</p>
    <div class="progress" role="status">
      <img alt="" :src="bend" width="56" height="56" />
      <strong v-if="trip.work === 'running'">{{
        c.progress[trip.completed]
      }}</strong>
      <strong v-else-if="trip.work === 'done'">{{ c.done }}</strong>
      <strong v-else-if="trip.work === 'stopped'">{{
        trip.completed ? c.paused : c.noChanges
      }}</strong>
    </div>
    <ol v-if="trip.completed">
      <li v-for="id in workSteps.slice(0, trip.completed)" :key="id">
        <SituateIcon name="check" />{{ copy.references[id].name }}
      </li>
    </ol>
    <div class="buttons">
      <SituateButton
        v-if="trip.work === 'running'"
        variant="secondary"
        @click="emit('action', { type: 'stop' })"
        >{{ c.stop }}</SituateButton
      >
      <template v-else>
        <SituateButton
          v-if="trip.completed < workSteps.length"
          @click="emit('action', { type: 'start' })"
          >{{ trip.completed ? c.resume : c.start }}</SituateButton
        >
        <SituateButton
          v-if="trip.completed"
          variant="secondary"
          @click="emit('action', { type: 'undo-step' })"
          >{{ c.undo }}</SituateButton
        >
      </template>
    </div>
  </template>
  <template v-else>
    <p class="meta">{{ copy.date }}</p>
    <h2>{{ copy.city }}</h2>
    <div class="stops">
      <ScheduleList v-if="trip.completed" :count="trip.completed" />
      <p v-else class="meta">{{ c.empty }}</p>
    </div>
    <label :for="noteId" class="note"
      >{{ c.note }}
      <SituateTextarea
        :id="noteId"
        rows="4"
        :placeholder="c.placeholder"
        :model-value="trip.note"
        @update:model-value="
          emit('action', { type: 'note', text: String($event) })
        "
      />
    </label>
  </template>
</template>

<style scoped>
.stops {
  min-height: 190px;
  display: flow-root;
}
.progress,
li {
  display: flex;
  align-items: center;
  gap: 12px;
}
img {
  object-fit: contain;
}
ol {
  padding: 0;
  list-style: none;
}
li {
  padding-block: 6px;
}
.situate-icon {
  color: var(--situate-violet-deep);
}
</style>
