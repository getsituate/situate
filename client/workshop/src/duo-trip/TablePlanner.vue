<script setup lang="ts">
import { useId } from "vue";
import { SituateButton, SituateIcon, SituateInput } from "../ui";
import { copy, type Side, type Trip, type TripAction } from "./model";
import ScheduleList from "./ScheduleList.vue";
defineProps<{ trip: Trip; side: Side }>();
const emit = defineEmits<{ action: [action: TripAction] }>();
const timeId = useId();
const c = copy.table;
</script>

<template>
  <div v-if="side === 'first'" class="day">
    <h2>{{ copy.city }}</h2>
    <ScheduleList :call="trip.call" />
  </div>
  <div v-else class="console">
    <p v-if="trip.previousCall && trip.voice === 'idle'" role="status">
      {{ c.moved.replace("{time}", trip.call) }}
    </p>
    <p v-else class="meta">{{ c.call }} · {{ trip.call }}</p>
    <template v-if="trip.voice === 'idle'">
      <SituateButton class="speak" @click="emit('action', { type: 'listen' })">
        <SituateIcon name="mic" />{{ c.dictate }}
      </SituateButton>
      <div class="buttons">
        <SituateButton
          variant="ghost"
          @click="emit('action', { type: 'manual' })"
          >{{ c.manual }}</SituateButton
        >
        <SituateButton
          v-if="trip.previousCall"
          variant="secondary"
          @click="emit('action', { type: 'undo-move' })"
          >{{ c.undo }}</SituateButton
        >
      </div>
    </template>
    <template v-else>
      <template v-if="trip.voice === 'listening'">
        <strong role="status">{{ c.listening }}</strong>
        <SituateButton
          class="speak"
          @click="emit('action', { type: 'review' })"
          >{{ c.stop }}</SituateButton
        >
      </template>
      <template v-else>
        <p v-if="trip.voice === 'review'">{{ c.transcript }}</p>
        <label :for="timeId"
          >{{ c.time }}
          <SituateInput
            :id="timeId"
            type="time"
            :model-value="trip.proposedTime"
            @update:model-value="
              emit('action', { type: 'time', value: String($event) })
            "
          />
        </label>
        <SituateButton
          :disabled="!trip.proposedTime || trip.proposedTime === trip.call"
          @click="emit('action', { type: 'move' })"
          >{{ c.apply }}</SituateButton
        >
      </template>
      <SituateButton
        variant="ghost"
        @click="emit('action', { type: 'cancel' })"
        >{{ c.cancel }}</SituateButton
      >
    </template>
  </div>
</template>

<style scoped>
.console {
  text-align: center;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  min-height: 100%;
  gap: 10px;
}
.console label,
.speak {
  display: flex;
  align-items: center;
  gap: 12px;
}
.console label {
  flex-wrap: wrap;
  justify-content: center;
}
.console input {
  width: auto;
}
.speak {
  min-height: 64px;
  font-size: var(--situate-text-body);
}
.day {
  max-width: 500px;
  margin: auto;
}
.day h2 {
  font-size: var(--situate-text-title);
}
.day :deep(.schedule) {
  font-size: var(--situate-text-lead);
  margin: 12px 0 0;
}
.day :deep(li) {
  padding-block: 10px;
}
</style>
