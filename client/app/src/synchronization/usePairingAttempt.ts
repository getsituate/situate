import { computed, onBeforeUnmount, ref } from "vue";
import { syncPairing, type PairingStart } from "./pairing";

type Done = "admitted" | "grantSent";
type Phase = "idle" | "waitingForCode" | "comparing" | "waitingForPeer";

async function waitForAccount(
  send: () => ReturnType<typeof syncPairing>,
  current: () => boolean,
) {
  const end = performance.now() + 30_000;
  while (current()) {
    const reply = await send();
    if (reply.kind !== "accountBusy" || !current()) return reply;
    const remaining = end - performance.now();
    if (remaining <= 0) return reply;
    await new Promise<void>((resolve) => {
      setTimeout(resolve, Math.min(250, remaining));
    });
  }
}

export function usePairingAttempt(
  success: Done,
  complete: (result: Done | "declined") => void,
) {
  const attempt = ref("");
  const phase = ref<Phase>("idle");
  const code = ref("");
  const busy = ref(false);
  const opening = ref(false);
  const error = ref("");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pendingPoll: Promise<void> | undefined;
  let openingRequest: symbol | undefined;
  let alive = true;

  function cancelOpening() {
    if (!opening.value) return;
    openingRequest = undefined;
    opening.value = false;
  }

  function stop(id: string) {
    if (id) void syncPairing({ action: "close", attempt: id }).catch(() => {});
  }
  function reset() {
    clearTimeout(timer);
    stop(attempt.value);
    attempt.value = "";
    code.value = "";
    phase.value = "idle";
  }
  onBeforeUnmount(() => {
    alive = false;
    cancelOpening();
    reset();
  });

  function poll() {
    clearTimeout(timer);
    if (alive && attempt.value)
      timer = setTimeout(() => {
        pendingPoll = dispatch("poll").finally(() => {
          pendingPoll = undefined;
        });
      }, 700);
  }
  function fail(cause: unknown) {
    reset();
    error.value = typeof cause === "string" ? cause : "syncPairing.failed";
  }
  async function begin(request: PairingStart) {
    if (busy.value || attempt.value) return;
    opening.value = busy.value = true;
    const selected = (openingRequest = Symbol());
    const current = () => alive && openingRequest === selected;
    try {
      const send = () => syncPairing(request);
      const reply =
        request.action === "join"
          ? await waitForAccount(send, current)
          : await send();
      if (!current()) {
        if (reply?.kind === "started") stop(reply.attempt);
        return;
      }
      if (reply?.kind === "accountBusy") throw "syncManagement.busy";
      if (reply?.kind !== "started") throw new Error();
      attempt.value = reply.attempt;
      phase.value = "waitingForCode";
      poll();
    } catch (cause) {
      if (current()) fail(cause);
    } finally {
      cancelOpening();
      busy.value = false;
    }
  }
  async function advance(action: "confirmMatch" | "decline") {
    if (!attempt.value || busy.value) return;
    const selected = attempt.value;
    busy.value = true;
    try {
      if (pendingPoll) await pendingPoll;
      if (alive && attempt.value === selected) await dispatch(action);
    } finally {
      busy.value = false;
    }
  }
  async function dispatch(action: "poll" | "confirmMatch" | "decline") {
    clearTimeout(timer);
    try {
      const selected = attempt.value;
      const send = () => syncPairing({ action, attempt: selected });
      const reply =
        action === "confirmMatch"
          ? await waitForAccount(
              send,
              () => alive && attempt.value === selected,
            )
          : await send();
      if (!alive || !reply) return;
      if (reply.kind === "accountBusy") {
        error.value = "syncManagement.busy";
        poll();
      } else if (reply.kind === success || reply.kind === "declined") {
        attempt.value = "";
        reset();
        complete(reply.kind);
      } else if (
        reply.kind === "waitingForCode" ||
        reply.kind === "waitingForPeer"
      ) {
        code.value = "";
        phase.value = reply.kind;
        poll();
      } else if (reply.kind === "comparing") {
        phase.value = reply.kind;
        code.value = reply.code;
      } else if (
        action !== "poll" ||
        reply.kind !== "awaitingDecision" ||
        phase.value !== "comparing"
      ) {
        throw new Error();
      }
    } catch (cause) {
      if (alive) fail(cause);
    }
  }
  return {
    phase,
    code,
    busy,
    opening,
    error,
    active: computed(() => !!attempt.value),
    begin,
    cancelOpening,
    advance,
  };
}
