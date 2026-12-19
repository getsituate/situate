<script setup lang="ts">
import { nextTick, onMounted, ref, useId, type InputHTMLAttributes } from "vue";
import { SituateInput } from "../ui";
import copy from "../localization/en.synchronization.json";
import { emailCode } from "./model";

const props = withDefaults(
  defineProps<{
    id: string;
    email: string | null;
    expectedCode?: string;
    focusOnMount?: boolean;
  }>(),
  { expectedCode: emailCode },
);
const emit = defineEmits<{ attempt: [code: string]; verify: [code: string] }>();
const codeAttrs = {
  type: "text",
  inputmode: "numeric",
  autocomplete: "one-time-code",
} satisfies InputHTMLAttributes;
const field = useId();
const hint = useId();
const error = useId();
const input = ref<InstanceType<typeof SituateInput>>();
const code = ref("");
const rejected = ref(false);

onMounted(() => {
  if (props.focusOnMount) void nextTick(() => input.value?.focus());
});

async function verify() {
  emit("attempt", code.value);
  if (code.value.trim() === props.expectedCode) {
    emit("verify", code.value);
    return;
  }
  rejected.value = true;
  await nextTick();
  input.value?.focus();
}
</script>

<template>
  <form :id="props.id" class="sync-code-form" @submit.prevent="verify">
    <div :id="hint" data-dialog-help>
      {{ copy.emailCodeHelp.replace("{email}", email ?? "") }}
    </div>
    <label :for="field">{{ copy.emailCodeLabel }}</label>
    <SituateInput
      :id="field"
      ref="input"
      v-model="code"
      required
      v-bind="codeAttrs"
      :aria-invalid="rejected || undefined"
      :aria-describedby="rejected ? `${hint} ${error}` : hint"
    />
    <div v-if="rejected" :id="error" role="alert">
      {{ copy.invalidCode }}
    </div>
  </form>
</template>

<style scoped>
.sync-code-form {
  display: grid;
  gap: var(--situate-space-2);
}
.sync-code-form label {
  font-size: var(--situate-text-small);
  font-weight: var(--situate-weight-emphasis);
}
.sync-code-form :deep(.situate-input) {
  inline-size: 100%;
  max-inline-size: none;
}
</style>
