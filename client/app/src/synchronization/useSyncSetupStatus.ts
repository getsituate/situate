import { listen } from "@tauri-apps/api/event";
import { shallowRef, watch } from "vue";
import { useSyncPilot } from "./pilot";
import {
  exchangeChanged,
  workspaceExchange,
  type ExchangeReply,
} from "./exchange-status";
import {
  workspaceSyncSetup,
  type SetupSnapshot,
  type SetupStatus,
  type Transfer,
  type TransferEvent,
} from "./setup";

export function useSyncSetupStatus(
  scope: () => string | undefined,
  mobile: () => boolean,
) {
  const { enabled } = useSyncPilot(() => !!scope() && !mobile());
  const sync = shallowRef<SetupSnapshot | null>(null);
  watch(
    [scope, enabled],
    async ([workspace, enabled], _, onCleanup) => {
      sync.value = null;
      if (!workspace || !enabled) return;
      let active = true;
      let published = false;
      let latestTransfer: Transfer | null | undefined;
      let exchangeUpdates = 0;
      const applyExchange = (reply: ExchangeReply) => {
        if (!active || reply.scope !== workspace || !sync.value) return;
        if (sync.value.status === "published" || sync.value.status === "linked")
          sync.value = { ...sync.value, exchange: reply.status };
      };
      const readExchange = async () => {
        if (
          sync.value?.status !== "published" &&
          sync.value?.status !== "linked"
        )
          return;
        const updates = exchangeUpdates;
        const reply = await workspaceExchange(workspace, {
          action: "status",
        }).catch(() => null);
        if (reply && updates === exchangeUpdates) applyExchange(reply);
      };
      const listeners = [
        listen<string>("workspace-sync-published", ({ payload }) => {
          if (!active || payload !== workspace) return;
          published = true;
          sync.value = { ...sync.value, status: "published", transfer: null };
          void readExchange();
        }),
        listen<TransferEvent>("workspace-sync-transfer", ({ payload }) => {
          if (!active || payload.scope !== workspace || published) return;
          latestTransfer = payload.transfer;
          if (sync.value)
            sync.value = {
              status:
                payload.transfer && sync.value.status === "local"
                  ? "pending"
                  : sync.value.status,
              transfer: payload.transfer,
              exchange: sync.value.exchange,
            };
        }),
        listen<ExchangeReply>(exchangeChanged, ({ payload }) => {
          if (!active || payload.scope !== workspace) return;
          exchangeUpdates++;
          applyExchange(payload);
        }),
      ].map((listener) => listener.catch(() => undefined));
      onCleanup(() => {
        active = false;
        for (const listener of listeners)
          void listener.then((stop) => stop?.());
      });
      await Promise.all(listeners);
      if (!active) return;
      const reply = await workspaceSyncSetup(workspace, {
        action: "status",
      }).catch(() => null);
      if (!active || published || reply?.kind !== "status" || !reply.status)
        return;
      const transfer =
        latestTransfer === undefined
          ? (reply.transfer ?? null)
          : latestTransfer;
      sync.value = {
        status: transfer && reply.status === "local" ? "pending" : reply.status,
        transfer,
      };
      await readExchange();
    },
    { immediate: true },
  );

  function updateStatus(workspace: string, status: SetupStatus) {
    if (workspace !== scope() || !enabled.value || !sync.value) return;
    if (sync.value.status === "published" && status !== "published") return;
    sync.value = {
      ...sync.value,
      status,
      transfer: status === "published" ? null : sync.value.transfer,
    };
  }
  return { sync, updateStatus };
}
