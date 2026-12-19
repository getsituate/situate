<script setup lang="ts">
import {
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  useId,
  useTemplateRef,
} from "vue";
import { localizeError, t, type MessageKey } from "@situate/localization";
import { SituateButton, SituateDialog } from "@situate/ui";
import ErrorDialog from "../errors/ErrorDialog.vue";
import SyncIdentity from "./SyncIdentity.vue";
import { syncAccount, type AccountSession } from "./pilot";

const props = defineProps<{ email: string }>();
const emit = defineEmits<{ close: [] }>();
const id = useId();
const heading = useTemplateRef<HTMLElement>("heading");
const cancel = useTemplateRef<InstanceType<typeof SituateButton>>("cancel");
type Row = AccountSession & { name: string };
const sessions = ref<Row[]>([]);
const selection = ref<{ target: Row; callerSessionId: string }>();
const busy = ref(false);
const error = ref<MessageKey>();
const notice = ref<string>();
const numbers = new Map<string, number>();
let uncertain: string | undefined;
let trigger: HTMLElement | undefined;
let active = true;
onBeforeUnmount(() => (active = false));
onMounted(refresh);

function rows(items: AccountSession[]): Row[] {
  if (
    items.filter((item) => item.current).length !== 1 ||
    new Set(items.map((item) => item.sessionId)).size !== items.length
  )
    throw new Error();
  const names = items.map(
    (item) => item.hostname || t("syncIdentity.unnamedDevice"),
  );
  return items.map((item, index) => {
    const name = names[index]!;
    if (
      names.indexOf(name) !== names.lastIndexOf(name) &&
      !numbers.has(item.sessionId)
    )
      numbers.set(item.sessionId, numbers.size + 1);
    const number = numbers.get(item.sessionId);
    return {
      ...item,
      name: number ? t("syncSessions.numbered", { name, number }) : name,
    };
  });
}

function failure(cause: unknown) {
  return (cause as { reason?: unknown } | null)?.reason;
}

async function list() {
  sessions.value = [];
  try {
    const reply = await syncAccount({
      action: "listSessions",
      email: props.email,
    });
    if (!active) return;
    if (reply.kind !== "sessions") throw new Error();
    sessions.value = rows(reply.sessions);
    if (uncertain) {
      if (sessions.value.some((item) => item.sessionId === uncertain))
        error.value = "syncSessions.stillActive";
      else notice.value = t("syncSessions.gone");
      uncertain = undefined;
    }
  } catch (cause) {
    if (!active) return;
    if (failure(cause) === "sessionExpired")
      error.value = uncertain
        ? "syncSessions.checkAfterSignIn"
        : "syncSessions.expired";
    else if (!uncertain && failure(cause) === "rejected")
      error.value = "syncSessions.denied";
    else
      error.value = uncertain
        ? "syncSessions.unconfirmed"
        : "syncSessions.loadFailed";
  }
}

async function refresh() {
  if (busy.value) return;
  busy.value = true;
  notice.value = undefined;
  await list();
  busy.value = false;
}

async function review(target: Row, event: MouseEvent) {
  const caller = sessions.value.find((item) => item.current);
  if (!caller || target.current || busy.value) return;
  trigger = event.currentTarget as HTMLElement;
  selection.value = { target, callerSessionId: caller.sessionId };
  await nextTick();
  cancel.value?.focus();
}

async function back() {
  if (!selection.value) return emit("close");
  if (busy.value) return;
  selection.value = undefined;
  await nextTick();
  trigger?.focus();
}

async function confirm() {
  if (!selection.value || busy.value) return;
  const {
    callerSessionId,
    target: { sessionId },
  } = selection.value;
  busy.value = true;
  notice.value = undefined;
  try {
    const reply = await syncAccount({
      action: "signOutSession",
      email: props.email,
      callerSessionId,
      sessionId,
    });
    if (!active) return;
    if (reply.kind === "sessionEnded") notice.value = t("syncSessions.ended");
    else if (reply.kind === "sessionChanged")
      notice.value = t("syncSessions.changed");
    else throw new Error();
  } catch (cause) {
    if (!active) return;
    switch (failure(cause)) {
      case "sessionExpired":
        error.value = "syncSessions.expired";
        break;
      case "rejected":
        error.value = "syncSessions.denied";
        break;
      case "conflict":
        error.value = "syncSessions.callerChanged";
        break;
      case "busy":
        error.value = "syncManagement.busy";
        break;
      default:
        uncertain = sessionId;
    }
  }
  selection.value = undefined;
  if (!error.value) await list();
  else if (error.value !== "syncManagement.busy") sessions.value = [];
  busy.value = false;
  await nextTick();
  if (!error.value) heading.value?.focus();
}

function dismiss() {
  const expired =
    error.value === "syncSessions.expired" ||
    error.value === "syncSessions.checkAfterSignIn";
  error.value = undefined;
  if (expired) emit("close");
  else void nextTick(() => heading.value?.focus());
}
</script>

<template>
  <SituateDialog
    open
    :aria-labelledby="`${id}-title`"
    :aria-describedby="
      selection ? `${id}-account ${id}-review` : `${id}-account`
    "
    @cancel.prevent="back"
  >
    <template #header>
      <h2 :id="`${id}-title`" ref="heading" tabindex="-1">
        {{ t(selection ? "syncSessions.confirm" : "syncSessions.title") }}
      </h2>
    </template>
    <p :id="`${id}-account`" class="account">
      {{ t("syncManagement.account", { email }) }}
    </p>
    <div v-if="selection" :id="`${id}-review`">
      <SyncIdentity kind="device" :name="selection.target.name" />
      <p>{{ t("syncSessions.effect") }}</p>
      <p>{{ t("syncSessions.local") }}</p>
    </div>
    <div v-show="!selection">
      <p v-if="notice" role="status">{{ notice }}</p>
      <ul v-if="sessions.length" role="list">
        <li v-for="(item, index) in sessions" :key="item.sessionId">
          <span :id="`${id}-${index}`"
            ><SyncIdentity
              kind="device"
              :name="item.name"
              :detail="item.current ? t('syncSessions.here') : undefined"
          /></span>
          <SituateButton
            v-if="!item.current"
            size="small"
            variant="secondary"
            :aria-describedby="`${id}-${index}`"
            :disabled="busy"
            @click="review(item, $event)"
            >{{ t("syncSessions.signOut") }}</SituateButton
          >
        </li>
      </ul>
    </div>
    <p v-if="busy" role="status">{{ t("workspace.working") }}</p>
    <template #actions>
      <SituateButton
        ref="cancel"
        autofocus
        size="small"
        variant="secondary"
        :disabled="busy && !!selection"
        @click="back"
        >{{
          t(selection ? "navigation.cancel" : "workspace.close")
        }}</SituateButton
      >
      <SituateButton
        v-if="selection"
        size="small"
        variant="danger"
        :disabled="busy"
        @click="confirm"
        >{{ t("syncSessions.signOut") }}</SituateButton
      >
      <SituateButton v-else size="small" :disabled="busy" @click="refresh">{{
        t("syncSessions.refresh")
      }}</SituateButton>
    </template>
  </SituateDialog>
  <ErrorDialog
    :open="!!error"
    :message="error ? localizeError(error) : ''"
    @dismiss="dismiss"
  />
</template>

<style scoped>
.account {
  overflow-wrap: anywhere;
}
ul {
  list-style: none;
  margin: 0;
  padding: 0;
}
li {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--situate-space-2);
  padding-block: var(--situate-space-2);
  flex-wrap: wrap;
}
li + li {
  border-block-start: var(--situate-stroke-divider) solid var(--situate-line);
}
li > span {
  min-inline-size: 0;
  flex: 1 1 12rem;
}
</style>
