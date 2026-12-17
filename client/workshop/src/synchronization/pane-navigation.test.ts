import { signedInAccounts } from "./sessions";
import { describe, expect, it } from "vitest";
import {
  createSimulation,
  reduceSimulation,
  type Command,
} from "../workshop/simulation";
import { activeTab } from "../tabs/model";
import { syncAccountTarget, syncPaneAddress } from "./pane-navigation";

function example() {
  let state = createSimulation("sync-settings-two-accounts");
  return {
    current: () => state,
    send: (command: Command) => (state = reduceSimulation(state, command)),
  };
}

describe("settings within the pane history", () => {
  it("restores pages without resending a sign-in code or reopening verification", () => {
    const { current, send } = example();
    const id = syncPaneAddress(current().tabs)!.id;
    const history = (delta: -1 | 1) =>
      send({ type: "tabs", action: { type: "history", id, delta } });
    send({
      type: "sync-action",
      paneId: id,
      action: { type: "account-settings" },
    });
    expect(activeTab(current().tabs)!.panes[id]!.history).toEqual([
      "chat",
      "settings:synchronization",
      syncAccountTarget("sample-1"),
    ]);
    send({
      type: "sync-action",
      paneId: id,
      action: {
        type: "account-action",
        email: "private@example.com",
        operation: "reauthenticate",
      },
    });
    send({
      type: "sync-action",
      paneId: id,
      action: { type: "request-code", email: "private@example.com" },
    });
    expect(current().synchronization).toMatchObject({
      step: "reauthenticate",
      email: "private@example.com",
    });
    history(-1);
    expect(current().synchronization?.step).toBe("overview");
    history(-1);
    expect(syncPaneAddress(current().tabs)?.target).toBe("chat");
    history(1);
    history(1);
    expect(current().synchronization).toMatchObject({
      step: "account-settings",
      email: null,
      confirmation: null,
      account: "private@example.com",
    });
    expect(signedInAccounts(current().sync)).toEqual([
      "private@example.com",
      "work@example.com",
    ]);
  });

  it("uses the addressed pane history and leaves other panes at their targets", () => {
    const { current, send } = example();
    const first = syncPaneAddress(current().tabs)!.id;
    send({
      type: "sync-action",
      paneId: first,
      action: { type: "account-settings" },
    });
    send({ type: "tabs", action: { type: "split", id: first, edge: "right" } });
    const second = syncPaneAddress(current().tabs)!.id;
    expect(second).not.toBe(first);
    send({
      type: "tabs",
      action: { type: "open", id: second, view: "settings:appearance" },
    });
    send({ type: "tabs", action: { type: "history", id: second, delta: -1 } });
    expect(syncPaneAddress(current().tabs)?.target).toBe("empty");
    send({ type: "tabs", action: { type: "select-pane", id: first } });
    expect(syncPaneAddress(current().tabs)?.target).toBe(
      syncAccountTarget("sample-1"),
    );
    expect(current().synchronization?.step).toBe("account-settings");
  });
});
