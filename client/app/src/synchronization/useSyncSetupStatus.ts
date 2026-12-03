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
    async ([workspace, pilotEnabled], _, onCleanup) => {
      sync.value = null;
      if (!workspace || !pilotEnabled) return;
      let active = true;
      let latestTransfer: Transfer | null | undefined;
      let exchangeVersion = 0;
      const isCurrent = () => active && scope() === workspace && enabled.value;
      const applyExchange = (reply: ExchangeReply) => {
        if (!isCurrent() || reply.scope !== workspace || !reply.status) return;
        exchangeVersion++;
        sync.value = {
          status: sync.value?.status === "published" ? "published" : "linked",
          transfer: null,
          exchange: { ...reply.status, preservedFiles: reply.preservedFiles },
        };
      };
      const readExchange = async () => {
        const version = ++exchangeVersion;
        const reply = await workspaceExchange(workspace, {
          action: "status",
        }).catch(() => null);
        if (reply && version === exchangeVersion) applyExchange(reply);
      };
      const readSetup = async () => {
        const reply = await workspaceSyncSetup(workspace, {
          action: "status",
        }).catch(() => null);
        const current = sync.value;
        if (
          !isCurrent() ||
          current?.status === "published" ||
          reply?.kind !== "status" ||
          !reply.status
        )
          return;
        if (current?.exchange) {
          if (reply.status === "published")
            sync.value = { ...current, status: "published" };
          return;
        }
        const transfer =
          latestTransfer === undefined
            ? (reply.transfer ?? null)
            : latestTransfer;
        sync.value = {
          status:
            transfer && reply.status === "local" ? "pending" : reply.status,
          transfer,
        };
      };
      const listeners = [
        listen<string>("workspace-sync-published", ({ payload }) => {
          if (!isCurrent() || payload !== workspace) return;
          sync.value = { ...sync.value, status: "published", transfer: null };
          void readExchange();
        }),
        listen<TransferEvent>("workspace-sync-transfer", ({ payload }) => {
          if (
            !isCurrent() ||
            payload.scope !== workspace ||
            sync.value?.status === "published" ||
            sync.value?.exchange
          )
            return;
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
          applyExchange(payload);
        }),
      ].map((listener) => listener.catch(() => undefined));
      onCleanup(() => {
        active = false;
        for (const listener of listeners)
          void listener.then((stop) => stop?.());
      });
      await Promise.all(listeners);
      if (isCurrent()) await Promise.all([readSetup(), readExchange()]);
    },
    { immediate: true },
  );

  function updateStatus(workspace: string, status: SetupStatus) {
    if (workspace !== scope() || !enabled.value || !sync.value) return;
    if (
      (sync.value.status === "published" || sync.value.exchange) &&
      status !== "published"
    )
      return;
    sync.value = {
      ...sync.value,
      status,
      transfer: status === "published" ? null : sync.value.transfer,
    };
  }
  return { sync, updateStatus };
}
