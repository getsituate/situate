<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, nextTick } from "vue";
import { api, type Session } from "./api";
import { messages, problem, status } from "./messages";
defineProps<{ expired: boolean }>();
const emit = defineEmits<{
  authenticated: [session: Session, started: number];
}>();
const email = ref("");
const code = ref("");
const challenge = ref("");
let previousChallengeId: string | undefined;
const pending = ref<"send" | "verify" | null>(null);
const error = ref<unknown>();
const failureDialog = ref<HTMLDialogElement>();
let active = true;
const remaining = ref(0);
const input = ref<HTMLInputElement>();
let interval: number | undefined;

function countdown() {
  const deadline = Date.now() + 60000;
  window.clearInterval(interval);
  remaining.value = 60;
  interval = window.setInterval(() => {
    remaining.value = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
    if (!remaining.value) window.clearInterval(interval);
  }, 1000);
}
async function focus() {
  await nextTick();
  input.value?.focus();
}
function change() {
  challenge.value = "";
  previousChallengeId = undefined;
  code.value = "";
  error.value = null;
  void focus();
}
async function submit(send: boolean) {
  if (pending.value) return;
  error.value = null;
  pending.value = send ? "send" : "verify";
  const started = Date.now();
  try {
    if (send) {
      const response = await api.code(email.value.trim());
      if (!active) return;
      previousChallengeId = challenge.value || undefined;
      challenge.value = response.challengeId;
      code.value = "";
      countdown();
    } else {
      const session = await api.verify(
        challenge.value,
        code.value,
        previousChallengeId,
      );
      emit("authenticated", session, started);
    }
  } catch (reason) {
    error.value = reason;
    if (status(reason) !== 401 && status(reason) !== 400)
      failureDialog.value?.showModal();
    if (!send) code.value = "";
  } finally {
    pending.value = null;
    void focus();
  }
}
onMounted(focus);
onBeforeUnmount(() => {
  active = false;
  window.clearInterval(interval);
});
</script>
<template>
  <section class="panel login">
    <h1>{{ challenge ? messages.check : messages.signin }}</h1>
    <p v-if="expired && !challenge" role="status">{{ messages.expired }}</p>
    <p v-if="challenge" role="status">{{ messages.instructions }}</p>
    <form autocomplete="off" @submit.prevent="submit(!challenge)">
      <label v-if="challenge"
        >{{ messages.signInCode }}
        <input
          ref="input"
          :aria-invalid="!!error && [400, 401].includes(status(error))"
          :aria-describedby="
            error && [400, 401].includes(status(error))
              ? 'validation'
              : undefined
          "
          v-model="code"
          class="code"
          :disabled="!!pending"
          inputmode="numeric"
          pattern="[0-9]{6}"
          maxlength="6"
          autocomplete="one-time-code"
          required
        />
      </label>
      <label v-else
        >{{ messages.email }}
        <input
          ref="input"
          :aria-invalid="status(error) === 400"
          :aria-describedby="status(error) === 400 ? 'validation' : undefined"
          v-model="email"
          type="email"
          :disabled="!!pending"
          required
          autocomplete="off"
          autocapitalize="none"
          spellcheck="false"
        />
      </label>
      <p
        v-if="error && [400, 401].includes(status(error))"
        id="validation"
        role="alert"
      >
        {{ status(error) === 401 ? messages.invalid : problem(error) }}
      </p>
      <button type="submit" class="primary" :disabled="!!pending">
        {{
          pending === "send"
            ? messages.sending
            : pending === "verify"
              ? messages.checking
              : challenge
                ? messages.signin
                : messages.send
        }}
      </button>
    </form>
    <div v-if="challenge" class="actions">
      <button :disabled="!!pending || remaining > 0" @click="submit(true)">
        {{ messages.resend
        }}<template v-if="remaining"> ({{ remaining }} s)</template>
      </button>
      <button :disabled="!!pending" @click="change">
        {{ messages.change }}
      </button>
    </div>
    <dialog ref="failureDialog" aria-labelledby="login-error" @close="focus">
      <div class="bar">
        <h2 id="login-error">{{ messages.error }}</h2>
        <button autofocus @click="failureDialog?.close()">
          {{ messages.close }}
        </button>
      </div>
      <p class="content" role="alert">{{ problem(error) }}</p>
    </dialog>
  </section>
</template>
