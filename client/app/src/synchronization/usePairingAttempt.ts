import { computed, onBeforeUnmount, ref } from "vue";
import { syncPairing, type PairingStart } from "./pairing";
import { pairingRequestId } from "./sync-names";

type Done = "admitted" | "grantSent";
type Phase = "idle" | "waitingForCode" | "comparing" | "waitingForPeer";

export function usePairingAttempt(
  success: Done,
  complete: (result: Done | "declined") => void,
) {
  const attempt = ref("");
  const requestId = ref("");
  const phase = ref<Phase>("idle");
  const code = ref("");
  const busy = ref(false);
  const error = ref("");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let alive = true;

  function stop(id: string) {
    if (id) void syncPairing({ action: "close", attempt: id }).catch(() => {});
  }
  function reset() {
    clearTimeout(timer);
    stop(attempt.value);
    attempt.value = "";
    requestId.value = "";
    code.value = "";
    phase.value = "idle";
  }
  onBeforeUnmount(() => {
    alive = false;
    reset();
  });

  function poll() {
    clearTimeout(timer);
    if (alive && attempt.value)
      timer = setTimeout(() => {
        void advance("poll");
      }, 700);
  }
  function fail(cause: unknown) {
    reset();
    error.value = typeof cause === "string" ? cause : "syncPairing.failed";
  }
  async function begin(request: PairingStart) {
    if (busy.value || attempt.value) return;
    busy.value = true;
    try {
      const reply = await syncPairing(request);
      if (reply.kind !== "started") throw new Error();
      if (!alive) {
        stop(reply.attempt);
        return;
      }
      attempt.value = reply.attempt;
      requestId.value = pairingRequestId(reply.request);
      phase.value = "waitingForCode";
      poll();
    } catch (cause) {
      if (alive) fail(cause);
    } finally {
      busy.value = false;
    }
  }
  async function advance(action: "poll" | "confirmMatch" | "decline") {
    if (!attempt.value || busy.value) return;
    clearTimeout(timer);
    busy.value = true;
    try {
      const reply = await syncPairing({ action, attempt: attempt.value });
      if (!alive) return;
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
    } finally {
      busy.value = false;
    }
  }
  return {
    phase,
    requestId,
    code,
    busy,
    error,
    active: computed(() => !!attempt.value),
    begin,
    advance,
  };
}
