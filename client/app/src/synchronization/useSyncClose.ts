import { onScopeDispose, shallowRef } from "vue";
import type { Transfer } from "./setup";

type PendingClose = {
  scope: string;
  transfer: Transfer | null;
  phase: "checking" | "choice" | "waiting";
};

export function useSyncClose(close: (scope: string, pending: boolean) => void) {
  const pending = shallowRef<PendingClose>();
  let grace: ReturnType<typeof setTimeout> | undefined;
  function cancel() {
    clearTimeout(grace);
    pending.value = undefined;
  }
  onScopeDispose(cancel);
  return {
    pending,
    request(scope: string, transfer: Transfer) {
      if (pending.value?.scope === scope) return;
      cancel();
      pending.value = { scope, transfer, phase: "checking" };
      grace = setTimeout(() => {
        if (pending.value?.scope === scope)
          pending.value = { ...pending.value, phase: "choice" };
      }, 3000);
    },
    update(scope: string, transfer: Transfer | null) {
      if (transfer && pending.value?.scope === scope)
        pending.value = { ...pending.value, transfer };
    },
    published(scope: string) {
      const attempt = pending.value;
      if (attempt?.scope !== scope) return;
      if (attempt.phase === "choice") {
        pending.value = { ...attempt, transfer: null };
        return;
      }
      cancel();
      close(scope, false);
    },
    choose(choice: "wait" | "keep" | "close") {
      const attempt = pending.value;
      if (!attempt) return;
      if (choice === "wait" && attempt.transfer) {
        pending.value = { ...attempt, phase: "waiting" };
        return;
      }
      cancel();
      if (choice !== "keep")
        close(attempt.scope, choice === "close" && !!attempt.transfer);
    },
    cancel,
  };
}
