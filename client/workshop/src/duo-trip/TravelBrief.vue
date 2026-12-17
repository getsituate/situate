<script setup lang="ts">
import { ref, useId } from "vue";
import {
  SituateButton,
  SituateCheckbox,
  SituateIcon,
  SituateInput,
} from "../ui";
import {
  copy,
  icons,
  sources,
  type Side,
  type Trip,
  type TripAction,
  type Source,
} from "./model";
import tray from "../brand/assets/paper-tray.svg";

const props = defineProps<{ trip: Trip; side: Side }>();
const emit = defineEmits<{ action: [action: TripAction] }>();
const taskId = useId();
const reminderId = useId();
const c = copy.collect;
const dragType = "application/x-situate-trip-source";
const over = ref(false);
function drag(event: DragEvent, id: Source) {
  if (!event.dataTransfer) return;
  event.dataTransfer.effectAllowed = "copy";
  event.dataTransfer.setData(dragType, id);
}
function accept(event: DragEvent) {
  if (!event.dataTransfer?.types.includes(dragType)) return;
  event.preventDefault();
  event.dataTransfer.dropEffect = "copy";
  over.value = true;
}
function drop(event: DragEvent) {
  over.value = false;
  const id = sources.find(
    (item) => item === event.dataTransfer?.getData(dragType),
  );
  if (id) emit("action", { type: "add", source: id });
}
function toggle(source: Source) {
  emit("action", {
    type: props.trip.selected.includes(source) ? "remove" : "add",
    source,
  });
}
</script>

<template>
  <template v-if="side === 'first'">
    <p class="meta">{{ copy.date }}</p>
    <h2>{{ copy.city }}</h2>
    <div class="source-list">
      <button
        v-for="id in sources"
        :key="id"
        type="button"
        class="source-row"
        draggable="true"
        :aria-pressed="trip.selected.includes(id)"
        @dragstart="drag($event, id)"
        @click="toggle(id)"
      >
        <SituateIcon :name="icons[id]" />
        <span
          >{{ copy.references[id].name
          }}<small>{{ copy.references[id].summary }}</small></span
        >
        <SituateIcon :name="trip.selected.includes(id) ? 'check' : 'plus'" />
      </button>
    </div>
  </template>
  <div
    v-else
    class="brief"
    :class="{ over }"
    @dragover="accept"
    @dragleave.self="over = false"
    @drop.prevent="drop"
  >
    <template v-if="trip.checklist">
      <h2>{{ c.checklist }}</h2>
      <label
        v-for="id in trip.selected"
        :key="id"
        class="task"
        :for="`${taskId}-${id}`"
      >
        <SituateCheckbox
          :id="`${taskId}-${id}`"
          :checked="trip.checked.includes(id)"
          @change="emit('action', { type: 'check', key: id })"
        />
        <span>{{ copy.references[id].task }}</span>
      </label>
      <p v-if="trip.note">{{ trip.note }}</p>
      <SituateButton
        variant="secondary"
        @click="emit('action', { type: 'edit' })"
        >{{ c.edit }}</SituateButton
      >
    </template>
    <template v-else>
      <div class="drop-zone" aria-live="polite">
        <template v-if="!trip.selected.length">
          <img :src="tray" alt="" width="88" height="68" />
          <strong>{{ over ? c.drop : c.empty }}</strong>
        </template>
        <button
          v-for="id in trip.selected"
          :key="id"
          type="button"
          class="source-row"
          :aria-label="c.remove.replace('{name}', copy.references[id].name)"
          @click="toggle(id)"
        >
          <SituateIcon :name="icons[id]" />{{ copy.references[id].name
          }}<SituateIcon name="close" />
        </button>
      </div>
      <label class="note" :for="reminderId"
        >{{ c.reminder }}
        <SituateInput
          :id="reminderId"
          :model-value="trip.note"
          :placeholder="c.placeholder"
          @update:model-value="
            emit('action', { type: 'note', text: String($event) })
          "
        />
      </label>
      <SituateButton
        :disabled="!trip.selected.length"
        @click="emit('action', { type: 'make' })"
        >{{ c.make }}</SituateButton
      >
    </template>
  </div>
</template>

<style scoped>
.brief {
  min-height: 100%;
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.over {
  outline: 3px solid var(--situate-violet-deep);
  outline-offset: var(--situate-focus-offset);
  border-radius: var(--situate-radius-note);
  background: var(--situate-lilac);
}
.over > * {
  pointer-events: none;
}
.drop-zone {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-height: 168px;
  border: 1px dashed var(--situate-control-line);
  border-radius: var(--situate-radius-note);
  padding: 10px;
  justify-content: center;
  text-align: center;
}
img {
  align-self: center;
  object-fit: contain;
}
small {
  display: block;
  color: var(--situate-muted);
  font-weight: 400;
}
</style>
