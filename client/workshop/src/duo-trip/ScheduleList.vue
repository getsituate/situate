<script setup lang="ts">
import { computed } from "vue";
import { copy, times, workSteps } from "./model";

const props = defineProps<{ count?: number; call?: string }>();
const rows = computed(() => {
  const events = workSteps
    .slice(0, props.count)
    .map((id, index) => ({
      id: String(id),
      time: times[id],
      label: copy.work.steps[index],
    }));
  if (props.call)
    events.push({ id: "call", time: props.call, label: copy.table.call });
  return events.sort((a, b) => a.time.localeCompare(b.time));
});
</script>

<template>
  <ol class="schedule">
    <li v-for="row in rows" :key="row.id" :class="{ call: row.id === 'call' }">
      <time>{{ row.time }}</time
      ><span>{{ row.label }}</span>
    </li>
  </ol>
</template>

<style scoped>
.schedule {
  list-style: none;
  padding: 0;
  margin: 20px 0;
}
li {
  display: flex;
  align-items: baseline;
  gap: 14px;
  padding: 12px 10px;
  line-height: 1.4;
  border-bottom: 1px solid var(--situate-line);
}
time {
  font-variant-numeric: tabular-nums;
  font-weight: 650;
}
.call {
  border-color: transparent;
  border-radius: var(--situate-radius-control);
  color: var(--situate-violet-deep);
  background: var(--situate-lilac);
  font-weight: 600;
}
</style>
