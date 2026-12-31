<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import {
  api,
  type CreatedToken,
  type ReportToken,
  type TokenAction,
} from "./api";
import { date, messages, problem, status } from "./messages";

const emit = defineEmits<{ close: []; expired: [] }>();
const dialog = ref<HTMLDialogElement>();
const tokens = ref<ReportToken[]>([]);
const created = ref<CreatedToken>();
const pending = ref<TokenAction["action"]>();
const writing = computed(
  () => pending.value === "createToken" || pending.value === "revokeToken",
);
const confirm = ref("");
const failure = ref("");
const copied = ref(false);
const copyFailed = ref(false);
let disposed = false;

async function run(command: TokenAction) {
  if (pending.value) return;
  pending.value = command.action;
  failure.value = "";
  try {
    const result = await api.tokens(command);
    if (disposed) return;
    if (command.action === "createToken") {
      if (!result.created?.id || !result.created.secret) throw new TypeError();
      created.value = result.created;
    }
    tokens.value = result.tokens;
  } catch (error) {
    if (disposed) return;
    if (status(error) === 401 || status(error) === 404) return emit("expired");
    if (status(error) === 409) failure.value = messages.tokenLimit;
    else if (
      command.action !== "listTokens" &&
      (!status(error) || status(error) >= 500 || status(error) === 408)
    )
      failure.value = messages.tokenUncertain;
    else failure.value = problem(error);
  } finally {
    pending.value = undefined;
    confirm.value = "";
  }
}

async function copy() {
  if (!created.value) return;
  try {
    await navigator.clipboard.writeText(created.value.secret);
    copied.value = true;
    copyFailed.value = false;
  } catch {
    copyFailed.value = true;
    copied.value = false;
  }
}

onMounted(() => {
  dialog.value?.showModal();
  void run({ action: "listTokens" });
});
onBeforeUnmount(() => {
  disposed = true;
  created.value = undefined;
});
</script>

<template>
  <dialog
    ref="dialog"
    aria-labelledby="tokens-title"
    @cancel="writing && $event.preventDefault()"
    @close="emit('close')"
  >
    <div class="bar">
      <h2 id="tokens-title">{{ messages.tokens }}</h2>
      <button autofocus :disabled="writing" @click="dialog?.close()">
        {{ messages.close }}
      </button>
    </div>
    <div class="content token-panel">
      <p>{{ messages.tokenScope }}</p>
      <template v-if="created">
        <p>
          {{ messages.tokenId }}: <code>{{ created.id }}</code>
        </p>
        <p role="status">{{ messages.saveToken }}</p>
        <code class="description" tabindex="0">{{ created.secret }}</code>
        <button class="primary" @click="copy">
          {{ copied ? messages.copied : messages.copyToken }}
        </button>
        <p v-if="copyFailed" role="alert">{{ messages.copyFailed }}</p>
      </template>
      <template v-else-if="failure">
        <p role="alert">{{ failure }}</p>
        <button @click="run({ action: 'listTokens' })">
          {{ messages.reloadTokens }}
        </button>
      </template>
      <p v-else-if="pending === 'listTokens'" role="status">
        {{ messages.loading }}
      </p>
      <template v-else>
        <button
          class="primary"
          :disabled="!!pending || !!confirm"
          @click="run({ action: 'createToken' })"
        >
          {{
            pending === "createToken"
              ? messages.creatingToken
              : messages.createToken
          }}
        </button>
        <p v-if="!tokens.length" role="status">{{ messages.noTokens }}</p>
        <ul v-else>
          <li v-for="token in tokens" :key="token.id" class="token-row">
            <div>
              <code>{{ token.id }}</code>
              <p>{{ messages.created }}: {{ date(token.createdAt) }}</p>
              <p>{{ messages.expires }}: {{ date(token.expiresAt) }}</p>
            </div>
            <div v-if="confirm === token.id">
              <p role="alert">{{ messages.confirmRevoke }}</p>
              <div class="actions">
                <button :disabled="!!pending" @click="confirm = ''">
                  {{ messages.cancel }}
                </button>
                <button
                  :disabled="!!pending"
                  class="primary"
                  @click="run({ action: 'revokeToken', id: token.id })"
                >
                  {{ pending ? messages.revoking : messages.revoke }}
                </button>
              </div>
            </div>
            <button
              v-else
              :disabled="!!pending || !!confirm"
              @click="confirm = token.id"
            >
              {{ messages.revoke }}
            </button>
          </li>
        </ul>
      </template>
    </div>
  </dialog>
</template>

<style scoped>
.token-panel {
  display: grid;
  gap: 1rem;
  grid-template-columns: minmax(0, 1fr);
}
.token-panel > button {
  justify-self: start;
}
.token-panel > code {
  user-select: all;
}
.token-row {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: center;
  padding: 1rem 0;
  gap: 0.75rem;
}
</style>
