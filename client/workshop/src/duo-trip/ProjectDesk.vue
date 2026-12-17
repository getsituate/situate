<script setup lang="ts">
import { useId } from "vue";
import { SituateCheckbox, SituateTextarea } from "../ui";
import { copy, type Trip, type Side, type TripAction } from "./model";
import map from "../brand/assets/folded-map.svg";
defineProps<{ trip: Trip; side: Side }>();
const emit = defineEmits<{ action: [action: TripAction] }>();
const taskId = useId();
const c = copy.desk;
</script>

<template>
  <template v-if="side === 'first'">
    <img :src="map" width="94" height="76" alt="" />
    <p class="meta">{{ copy.city }} · {{ copy.date }}</p>
    <h2>{{ c.heading }}</h2>
    <div class="tasks">
      <label
        v-for="(task, index) in c.items"
        :key="task"
        class="task"
        :for="`${taskId}-${index}`"
      >
        <SituateCheckbox
          :id="`${taskId}-${index}`"
          :checked="trip.checked.includes(String(index))"
          @change="emit('action', { type: 'check', key: String(index) })"
        />
        <span>{{ task }}</span>
      </label>
    </div>
    <p class="meta" role="status">
      {{ c.progress.replace("{count}", String(trip.checked.length)) }}
    </p>
  </template>
  <div v-else class="paper">
    <h2>{{ c.noteTitle }}</h2>
    <SituateTextarea
      appearance="plain"
      :aria-label="c.noteTitle"
      :model-value="trip.note"
      @update:model-value="
        emit('action', { type: 'note', text: String($event) })
      "
    />
  </div>
</template>

<style scoped>
img {
  object-fit: contain;
}
.tasks {
  margin-block: 18px;
}
.paper {
  background: var(--situate-note);
  border-radius: var(--situate-radius-note);
  padding: 20px;
  display: flex;
  flex-direction: column;
  min-height: 210px;
  height: 100%;
  gap: 16px;
}
textarea {
  flex: 1;
  min-height: 0;
  width: 100%;
  resize: none;
  padding: 4px;
  background: transparent;
  line-height: 1.7;
  border: none;
}
</style>
