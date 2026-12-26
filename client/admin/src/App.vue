<script setup lang="ts">
import { onMounted, onBeforeUnmount, ref, watch } from "vue";
import { api, type Session } from "./api";
import { messages, status } from "./messages";
import Login from "./SignIn.vue";
import Directory from "./SupportDirectory.vue";
import bend from "./brand/mini.svg";

const production = ref<boolean>();
const phase = ref<
  "checking" | "login" | "active" | "failed" | "locked" | "logoutFailed"
>("checking");
const expired = ref(false);
const recovery = ref<HTMLButtonElement>();
watch(recovery, (button) => button?.focus(), { flush: "post" });
let disposed = false;
let deadline = 0;
let generation = 0;
let timer: number | undefined;
const channel =
  typeof BroadcastChannel === "function"
    ? new BroadcastChannel("situate-admin-logout")
    : null;
channel?.addEventListener("message", () => {
  if (phase.value === "active" || phase.value === "checking") end(true);
});

function end(showNotice: boolean) {
  generation++;
  window.clearTimeout(timer);
  expired.value = showNotice;
  phase.value = "login";
}
function lock() {
  generation++;
  window.clearTimeout(timer);
  phase.value = "locked";
}
function activate(session: Session, started: number) {
  if (disposed) return;
  deadline = started + session.expiresIn * 1000;
  if (deadline <= Date.now()) {
    end(true);
    return;
  }
  phase.value = "active";
  timer = window.setTimeout(() => end(true), deadline - Date.now());
}
async function check() {
  const current = ++generation;
  phase.value = "checking";
  const started = Date.now();
  try {
    const session = await api.session((headers) => {
      if (current === generation)
        production.value =
          location.hostname === "admin.getsituate.com" &&
          headers.get("X-Situate-Environment") !== "test";
    });
    if (current === generation) activate(session, started);
  } catch (error) {
    if (current !== generation) return;
    if (status(error) === 401) end(false);
    else if (status(error) === 404) phase.value = "failed";
    else lock();
  }
}
async function logout() {
  end(false);
  phase.value = "checking";
  const current = generation;
  try {
    await api.logout();
  } catch (error) {
    if (current !== generation) return;
    if (status(error) !== 401) {
      phase.value = "logoutFailed";
      return;
    }
  }
  if (current === generation) {
    channel?.postMessage(null);
    end(false);
  }
}
function checkClock() {
  if (phase.value === "active" && Date.now() >= deadline) end(true);
}
onMounted(() => {
  document.addEventListener("visibilitychange", checkClock);
  void check();
});
onBeforeUnmount(() => {
  // pagehide unmounts this instance. A restored page starts with a new session check.
  disposed = true;
  end(false);
  deadline = 0;
  channel?.close();
  document.removeEventListener("visibilitychange", checkClock);
});
</script>
<template>
  <header>
    <div class="brand">
      <img :src="bend" width="32" height="32" alt="" />{{ messages.title }}
    </div>
    <span
      v-if="production !== undefined"
      class="environment"
      :class="{ production }"
      >{{ production ? messages.production : messages.test }}</span
    >
    <button v-if="phase === 'active'" @click="logout">
      {{ messages.logout }}
    </button>
  </header>
  <main>
    <Directory
      v-if="phase === 'active'"
      @expired="end(true)"
      @unverified="lock"
    />
    <div v-else class="gate">
      <Login
        v-if="phase === 'login'"
        :expired="expired"
        @authenticated="activate"
      />
      <section v-else-if="phase !== 'checking'" class="panel">
        <h1>{{ messages.error }}</h1>
        <template v-if="phase === 'logoutFailed'">
          <p role="alert">{{ messages.logoutError }}</p>
          <button ref="recovery" class="primary" @click="logout">
            {{ messages.logout }}
          </button>
        </template>
        <template v-else>
          <p role="alert">
            {{ phase === "locked" ? messages.sessionError : messages.failed }}
          </p>
          <button ref="recovery" class="primary" @click="check">
            {{ phase === "locked" ? messages.recheck : messages.retry }}
          </button>
          <button v-if="phase === 'locked'" @click="logout">
            {{ messages.logout }}
          </button>
        </template>
      </section>
      <p v-else role="status">{{ messages.loading }}</p>
    </div>
  </main>
</template>
