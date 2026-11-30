<script setup lang="ts">
import { ref, useId } from "vue";
import { SituateButton } from "../ui";

const emit = defineEmits<{
  back: [];
  resolve: [version: "local" | "remote"];
}>();
const choice = ref<"local" | "remote">();
const field = useId();
</script>

<template>
  <section class="sync-conflict" aria-labelledby="sync-conflict-title">
    <h3 id="sync-conflict-title">Sync conflicts</h3>
    <form @submit.prevent="choice && emit('resolve', choice)">
      <fieldset>
        <legend>Weekend plan.md</legend>
        <div class="sync-conflict-versions">
          <label>
            <span
              ><input
                v-model="choice"
                type="radio"
                :name="field"
                value="local"
                required
              />
              This device</span
            >
            <span class="sync-conflict-text"
              >Meet at the station at 10:00.</span
            >
          </label>
          <label>
            <span
              ><input
                v-model="choice"
                type="radio"
                :name="field"
                value="remote"
                required
              />
              Other device</span
            >
            <span class="sync-conflict-text"
              >Meet at the station at 11:00.</span
            >
          </label>
        </div>
      </fieldset>
      <div class="sync-conflict-actions">
        <SituateButton variant="secondary" size="small" @click="emit('back')"
          >Resolve later</SituateButton
        >
        <SituateButton type="submit" size="small"
          >Keep selected version</SituateButton
        >
      </div>
    </form>
  </section>
</template>

<style scoped>
.sync-conflict fieldset {
  border: 0;
  padding: 0;
  margin: var(--situate-space-4) 0;
  min-inline-size: 0;
}
.sync-conflict legend {
  font-weight: var(--situate-weight-emphasis);
  margin-block-end: var(--situate-space-3);
}
.sync-conflict-versions {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 12rem), 1fr));
  gap: var(--situate-space-3);
}
.sync-conflict-versions label {
  display: grid;
  gap: var(--situate-space-2);
  padding: var(--situate-space-3);
  border: 1px solid var(--situate-control-line);
  border-radius: var(--situate-radius-control);
}
.sync-conflict-text {
  font-family: var(--situate-font-mono);
}
.sync-conflict-actions {
  display: flex;
  gap: var(--situate-space-2);
  flex-wrap: wrap;
}
</style>
