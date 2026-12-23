import { onScopeDispose, shallowRef } from "vue";
import { integratedTime, type ExchangeStatus } from "./exchange-status";
import type { Transfer } from "./setup";

type PendingClose = {
  scope: string;
  phase: "checking" | "choice" | "waiting";
} & (
  | { kind: "setup"; transfer: Transfer }
  | { kind: "exchange"; exchange: ExchangeStatus }
  | { kind: "unavailable" }
);

export function useSyncClose(close: (scope: string, pending: boolean) => void) {
  const pending = shallowRef<PendingClose>();
  let grace: ReturnType<typeof setTimeout> | undefined;
  let generation = 0;
  let ticket: number | null = null;

  function cancel() {
    generation++;
    ticket = null;
    clearTimeout(grace);
    pending.value = undefined;
  }
  onScopeDispose(cancel);

  function start(next: PendingClose) {
    if (pending.value?.scope === next.scope) return false;
    cancel();
    pending.value = next;
    if (next.phase === "checking") {
      grace = setTimeout(() => {
        if (pending.value?.scope === next.scope)
          pending.value = { ...pending.value, phase: "choice" };
      }, 3000);
    }
    return true;
  }

  function finish(scope: string) {
    cancel();
    close(scope, false);
  }

  function exchangeChanged(scope: string, exchange: ExchangeStatus | null) {
    const attempt = pending.value;
    if (
      attempt?.kind !== "exchange" ||
      attempt.scope !== scope ||
      !exchange ||
      exchange.bindingId !== attempt.exchange.bindingId ||
      (exchange.checkId !== null &&
        attempt.exchange.checkId !== null &&
        exchange.checkId < attempt.exchange.checkId)
    )
      return;
    if (
      ticket !== null &&
      exchange.checkId === ticket &&
      exchange.phase === "quiet" &&
      !exchange.knownPending &&
      integratedTime(exchange) !== null
    ) {
      finish(scope);
    } else {
      pending.value = { ...attempt, exchange };
    }
  }

  return {
    pending,
    request(scope: string, transfer: Transfer) {
      start({
        scope,
        kind: "setup",
        transfer,
        phase: "checking",
      });
    },
    requestUnavailable(scope: string) {
      start({ scope, kind: "unavailable", phase: "choice" });
    },
    requestExchange(
      scope: string,
      exchange: ExchangeStatus,
      check: () => Promise<ExchangeStatus | null>,
    ) {
      if (
        !start({
          scope,
          kind: "exchange",
          exchange,
          phase: "checking",
        })
      )
        return;
      const attemptGeneration = generation;
      const unavailable = () => {
        if (generation !== attemptGeneration) return;
        cancel();
        pending.value = { scope, kind: "unavailable", phase: "choice" };
      };
      void check()
        .then((reply) => {
          const attempt = pending.value;
          if (generation !== attemptGeneration || attempt?.kind !== "exchange")
            return;
          if (
            !reply ||
            reply.bindingId !== exchange.bindingId ||
            reply.checkId === null
          )
            return unavailable();
          ticket = reply.checkId;
          const observed = attempt.exchange;
          // The terminal event can arrive before the IPC returns the check ticket.
          const current =
            observed.checkId === ticket && observed.phase !== "checking"
              ? observed
              : reply;
          exchangeChanged(scope, current);
        })
        .catch(unavailable);
    },
    update(scope: string, transfer: Transfer | null) {
      if (
        transfer &&
        pending.value?.kind === "setup" &&
        pending.value.scope === scope
      )
        pending.value = { ...pending.value, transfer };
    },
    exchangeChanged,
    published(scope: string) {
      const attempt = pending.value;
      if (attempt?.kind !== "setup" || attempt.scope !== scope) return;
      finish(scope);
    },
    choose(choice: "wait" | "keep" | "close") {
      const attempt = pending.value;
      if (!attempt) return;
      if (choice === "wait") {
        pending.value = { ...attempt, phase: "waiting" };
        return;
      }
      cancel();
      if (choice === "close") close(attempt.scope, true);
    },
    cancel,
  };
}
