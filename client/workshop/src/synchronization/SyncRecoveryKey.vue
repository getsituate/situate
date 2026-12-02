<script setup lang="ts">
import { ref, useId } from "vue";
import copy from "../localization/en.synchronization.json";
import { SituateCheckbox } from "../ui";
import { recoveryKey } from "./model";

defineProps<{
  form: string;
  version: number;
  replacing: boolean;
}>();
const emit = defineEmits<{ saved: [] }>();
const field = useId();
const saved = ref(false);
</script>

<template>
  <form :id="form" class="recovery-key-form" @submit.prevent="emit('saved')">
    <div class="recovery-key-copy">
      <p v-if="replacing">{{ copy.recoveryReplacement }}</p>
      <template v-else>
        <p>{{ copy.recoveryEncryption }}</p>
        <p>{{ copy.recoveryAccess }}</p>
      </template>
      <p>{{ copy.recoveryStorage }}</p>
    </div>
    <code>{{ recoveryKey(version) }}</code>
    <label :for="field">
      <SituateCheckbox :id="field" v-model="saved" required />
      {{ copy.recoveryKeySaved }}
    </label>
  </form>
</template>

<style scoped>
.recovery-key-form {
  display: grid;
  align-items: start;
  gap: var(--situate-space-3);
}
.recovery-key-copy {
  display: grid;
  gap: var(--situate-space-3);
}
.recovery-key-form .recovery-key-copy p {
  margin: 0;
}
.recovery-key-form code {
  user-select: text;
  padding: var(--situate-space-3);
  border-radius: var(--situate-radius-control);
  background: var(--situate-paper);
  border: var(--situate-stroke-divider) solid var(--situate-control-line);
  overflow-wrap: anywhere;
}
.recovery-key-form label {
  display: flex;
  align-items: center;
  gap: var(--situate-space-2);
  min-block-size: var(--situate-target-min);
}
</style>
