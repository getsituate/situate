<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { SituateButton, SituateIcon } from "../ui";
import {
  copy,
  icons,
  sources,
  type Trip,
  type Side,
  type TripAction,
} from "./model";

const props = defineProps<{ trip: Trip; side: Side }>();
const emit = defineEmits<{ action: [action: TripAction] }>();
const source = computed(() => copy.references[props.trip.source]);
const replies = ref<HTMLElement>();
watch(
  () => props.trip.answers.join(),
  () => {
    replies.value?.lastElementChild?.scrollIntoView({ block: "nearest" });
  },
  { flush: "post" },
);
</script>

<template>
  <template v-if="side === 'first'">
    <p class="request">{{ copy.reference.request }}</p>
    <p>{{ copy.reference.reply }}</p>
    <div class="source-list">
      <button
        v-for="id in sources"
        :key="id"
        type="button"
        class="source-row"
        :aria-pressed="id === trip.source"
        @click="emit('action', { type: 'reference', source: id })"
      >
        <SituateIcon :name="icons[id]" />{{ copy.references[id].name
        }}<SituateIcon name="forward" />
      </button>
    </div>
    <div ref="replies" aria-live="polite">
      <div v-for="id in trip.answers" :key="id">
        <p class="request">{{ copy.references[id].question }}</p>
        <p>{{ copy.references[id].answer }}</p>
      </div>
    </div>
  </template>
  <template v-else>
    <article :key="trip.source" class="document">
      <SituateIcon :name="icons[trip.source]" />
      <h2>{{ source.name }}</h2>
      <p class="meta">{{ source.summary }}</p>
      <p>{{ source.detail }}</p>
      <p>
        <mark>{{ source.highlight }}</mark>
      </p>
      <p>{{ source.footer }}</p>
    </article>
    <SituateButton
      class="question"
      variant="secondary"
      @click="emit('action', { type: 'ask' })"
      ><SituateIcon name="chat" />{{ source.question }}</SituateButton
    >
  </template>
</template>

<style scoped>
.document {
  background: var(--situate-surface);
  border: 1px solid var(--situate-line);
  border-radius: var(--situate-radius-note);
  padding: 22px;
  margin-bottom: 16px;
}
.document > .situate-icon {
  color: var(--situate-violet-deep);
  margin-bottom: 24px;
  width: 28px;
  height: 28px;
}
mark {
  color: inherit;
  background: color-mix(in srgb, var(--situate-lemon) 63%, transparent);
}
.question {
  display: flex;
  align-items: center;
  gap: 10px;
  text-align: left;
}
</style>
