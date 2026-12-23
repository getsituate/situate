import { listen } from "@tauri-apps/api/event";
import { shallowRef, watch } from "vue";
import { supportsWorkspaceSync } from "../workspaces/api";
import { useSyncPilot } from "./pilot";
import {
  exchangeChanged,
  workspaceExchange,
  type ExchangeReply,
} from "./exchange-status";
import {
  workspaceSyncSetup,
  type PreviousConnection,
  type SetupSnapshot,
  type SetupStatus,
  type Transfer,
  type TransferEvent,
} from "./setup";

export function useSyncSetupStatus(
  scope: () => string | undefined,
  mobile: () => boolean,
) {
  const { enabled } = useSyncPilot(() =>
    supportsWorkspaceSync(scope(), mobile()),
  );
  const sync = shallowRef<SetupSnapshot | null>(null);
  let updateVersion = 0;
  let retiredBindings = new Set<string>();
  watch(
    [scope, enabled],
    async ([workspace, pilotEnabled], _, onCleanup) => {
      sync.value = null;
      const retired = (retiredBindings = new Set<string>());
      if (!workspace || !pilotEnabled) return;
      let active = true;
      let latestTransfer: Transfer | null | undefined;
      let exchangeVersion = 0;
      let setupVersion = 0;
      const isCurrent = () => active && scope() === workspace && enabled.value;
      const applyExchange = (reply: ExchangeReply) => {
        const incoming = reply.status;
        const current = sync.value;
        if (
          !isCurrent() ||
          reply.scope !== workspace ||
          !incoming ||
          retired.has(incoming.bindingId) ||
          incoming.bindingId === current?.previous?.bindingId
        )
          return;
        const reason =
          incoming.reason ??
          (incoming.phase === "checking" &&
          current?.exchange?.bindingId === incoming.bindingId
            ? current.exchange.reason
            : undefined);
        exchangeVersion++;
        sync.value = {
          status: current?.status === "published" ? "published" : "linked",
          transfer: null,
          exchange: {
            ...incoming,
            ...(reason ? { reason } : {}),
            preservedFiles: reply.preservedFiles,
          },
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
        const version = ++setupVersion;
        const update = updateVersion;
        const before = sync.value;
        const reply = await workspaceSyncSetup(workspace, {
          action: "status",
        }).catch(() => null);
        const current = sync.value;
        if (
          !isCurrent() ||
          version !== setupVersion ||
          update !== updateVersion ||
          reply?.kind !== "status" ||
          !reply.status
        )
          return;
        if (
          reply.status === "previousUnavailable" ||
          reply.status === "localAfterPrevious"
        ) {
          const previous =
            reply.previous ??
            before?.previous ??
            (before?.exchange?.reason
              ? {
                  bindingId: before.exchange.bindingId,
                  reason: before.exchange.reason,
                }
              : undefined);
          const bindingId = previous?.bindingId ?? before?.exchange?.bindingId;
          if (reply.status === "localAfterPrevious" && bindingId)
            retired.add(bindingId);
          if (
            (current?.exchange && current.exchange.bindingId !== bindingId) ||
            (reply.status === "previousUnavailable" &&
              bindingId &&
              retired.has(bindingId))
          )
            return;
          latestTransfer = undefined;
          exchangeVersion++;
          sync.value = {
            status: reply.status,
            transfer: null,
            ...(previous ? { previous } : {}),
          };
          return;
        }
        if (
          current?.status === "published" ||
          current?.status === "localAfterPrevious"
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
          if (
            !isCurrent() ||
            payload !== workspace ||
            sync.value?.status === "previousUnavailable" ||
            sync.value?.status === "localAfterPrevious"
          )
            return;
          setupVersion++;
          sync.value = { ...sync.value, status: "published", transfer: null };
          void readExchange();
        }),
        listen<string>("workspace-sync-connection-changed", ({ payload }) => {
          if (isCurrent() && payload === workspace) void readSetup();
        }),
        listen<TransferEvent>("workspace-sync-transfer", ({ payload }) => {
          if (
            !isCurrent() ||
            payload.scope !== workspace ||
            sync.value?.status === "published" ||
            sync.value?.status === "previousUnavailable" ||
            sync.value?.status === "localAfterPrevious" ||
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

  function updateStatus(
    workspace: string,
    status: SetupStatus,
    previous?: PreviousConnection,
  ) {
    if (workspace !== scope() || !enabled.value || !sync.value) return;
    if (status === "localAfterPrevious" || status === "previousUnavailable") {
      if (previous && status === "localAfterPrevious")
        retiredBindings.add(previous.bindingId);
      if (
        sync.value.exchange &&
        sync.value.exchange.bindingId !== previous?.bindingId
      )
        return;
      updateVersion++;
      sync.value = {
        status,
        transfer: null,
        ...(previous ? { previous } : {}),
      };
      return;
    }
    if (
      (sync.value.status === "published" || sync.value.exchange) &&
      status !== "published"
    )
      return;
    updateVersion++;
    sync.value = {
      ...sync.value,
      status,
      transfer: status === "published" ? null : sync.value.transfer,
    };
  }
  return { sync, updateStatus };
}
