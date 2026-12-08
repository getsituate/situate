import { onScopeDispose, shallowRef } from "vue";
import { integratedTime, type ExchangeStatus } from "./exchange-status";
import type { Transfer } from "./setup";

type PendingClose = {
  scope: string;
  phase: "checking" | "choice" | "waiting";
  ready: boolean;
} & (
  | { kind: "setup"; transfer: Transfer | null }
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

  function ready(attempt: PendingClose) {
    if (attempt.phase === "choice") {
      pending.value = { ...attempt, ready: true };
      return;
    }
    cancel();
    close(attempt.scope, false);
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
    const updated = { ...attempt, exchange, ready: false };
    pending.value = updated;
    if (
      ticket !== null &&
      exchange.checkId === ticket &&
      exchange.phase === "quiet" &&
      !exchange.knownPending &&
      integratedTime(exchange) !== null
    )
      ready(updated);
  }

  return {
    pending,
    request(scope: string, transfer: Transfer) {
      start({
        scope,
        kind: "setup",
        transfer,
        phase: "checking",
        ready: false,
      });
    },
    requestUnavailable(scope: string) {
      start({ scope, kind: "unavailable", phase: "choice", ready: false });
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
          ready: false,
        })
      )
        return;
      const attemptGeneration = generation;
      void check()
        .then((reply) => {
          const attempt = pending.value;
          if (
            generation !== attemptGeneration ||
            attempt?.kind !== "exchange" ||
            !reply ||
            reply.bindingId !== exchange.bindingId
          )
            return;
          ticket = reply.checkId;
          const observed = attempt.exchange;
          // The terminal event can arrive before the IPC returns the check ticket.
          const current =
            observed.checkId === ticket && observed.phase !== "checking"
              ? observed
              : reply;
          exchangeChanged(scope, current);
        })
        .catch(() => {});
    },
    update(scope: string, transfer: Transfer | null) {
      if (
        transfer &&
        pending.value?.kind === "setup" &&
        pending.value.scope === scope &&
        !pending.value.ready
      )
        pending.value = { ...pending.value, transfer };
    },
    exchangeChanged,
    published(scope: string) {
      const attempt = pending.value;
      if (attempt?.kind !== "setup" || attempt.scope !== scope) return;
      ready({ ...attempt, transfer: null });
    },
    choose(choice: "wait" | "keep" | "close") {
      const attempt = pending.value;
      if (!attempt) return;
      if (choice === "wait" && !attempt.ready) {
        pending.value = { ...attempt, phase: "waiting" };
        return;
      }
      cancel();
      if (choice !== "keep")
        close(attempt.scope, choice === "close" && !attempt.ready);
    },
    cancel,
  };
}
