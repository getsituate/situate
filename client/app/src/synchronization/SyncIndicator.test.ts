import { enableAutoUnmount, mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@situate/localization";
import SyncIndicator from "./SyncIndicator.vue";
import SyncCloseDialog from "./SyncCloseDialog.vue";
import SyncSettingsHelp from "./SyncSettingsHelp.vue";
import type { ExchangeStatus } from "./exchange-status";
import type { Transfer } from "./setup";

const transfer: Transfer = {
  state: "working",
  progress: { uploaded: 1234567, total: 3500000 },
};
const exchange: ExchangeStatus = {
  bindingId: "garden",
  phase: "quiet",
  checkId: 1,
  knownPending: false,
  lastIntegratedAt: 1700000000000,
};

enableAutoUnmount(afterEach);
beforeEach(() => vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false));
afterEach(() => vi.unstubAllGlobals());

it("updates upload details in the open menu and switches to direct settings access on interruption", async () => {
  const view = mount(SyncIndicator, {
    attachTo: document.body,
    props: {
      sync: {
        status: "pending",
        transfer: { state: "working", progress: null },
      },
    },
  });
  const trigger = view.get("button");
  expect(trigger.attributes("aria-label")).toBe("Synchronization: Uploading");
  await trigger.trigger("keydown", { key: "ArrowDown" });
  expect(trigger.attributes("aria-expanded")).toBe("true");
  expect(
    view.get('[role="progressbar"]').attributes("aria-valuetext"),
  ).toBeUndefined();
  await view.setProps({ sync: { status: "pending", transfer } });
  expect(view.get('[role="progressbar"]').attributes()).toMatchObject({
    "aria-valuenow": "1234567",
    "aria-valuemax": "3500000",
    "aria-valuetext": "35% (1.23 of 3.5 MB)",
  });
  expect(view.get('[role="menu"]').text()).toContain("35% (1.23 of 3.5 MB)");
  await view.setProps({
    sync: {
      status: "pending",
      transfer: { state: "working", progress: { uploaded: 999, total: 1000 } },
    },
  });
  expect(view.get('[role="menu"]').text()).toContain("99%");
  await view.setProps({
    sync: {
      status: "pending",
      transfer: { ...transfer, state: "attention", capacity: false },
    },
  });
  expect(view.find('[role="menu"]').exists()).toBe(false);
  expect(trigger.attributes("aria-description")).toBe(
    "Synchronization settings",
  );
  await trigger.trigger("click");
  expect(view.emitted("settings")).toEqual([[]]);
});

it("does not claim pending changes are current even with a previous integration", async () => {
  const sync = { status: "linked", transfer: null, exchange } as const;
  const view = mount(SyncIndicator, {
    attachTo: document.body,
    props: { sync },
  });
  const trigger = view.get("button");
  expect(trigger.attributes("aria-label")).toContain("Up to date");
  await view.setProps({
    sync: { ...sync, exchange: { ...exchange, knownPending: true } },
  });
  expect(trigger.attributes("aria-label")).toContain("Changes pending");
  await trigger.trigger("click");
  await view.get('[role="menuitem"]').trigger("click");
  expect(view.emitted("settings")).toEqual([[]]);
  expect(trigger.attributes("aria-expanded")).toBe("false");
  await view.setProps({
    sync: { ...sync, exchange: { ...exchange, phase: "signInRequired" } },
  });
  expect(trigger.attributes("aria-haspopup")).toBeUndefined();
});

it("offers only cancellation while checking, then allows waiting or closing with local changes", async () => {
  const view = mount(SyncCloseDialog, {
    props: { phase: "checking", transfer, unavailable: false },
  });
  expect(view.findAll("button").map((b) => b.text())).toEqual(["Keep open"]);
  expect(view.get('[role="progressbar"]').attributes("aria-valuenow")).toBe(
    "1234567",
  );
  await view.get("dialog").trigger("cancel");
  await view.setProps({ phase: "choice" });
  expect(view.text()).toContain(t("syncClose.keepLocal"));
  await view
    .findAll("button")
    .find((b) => b.text() === "Keep waiting")!
    .trigger("click");
  await view.setProps({ phase: "waiting" });
  expect(view.get("h2").text()).toBe(t("syncClose.waiting"));
  expect(view.text()).not.toContain("Keep waiting");
  await view
    .findAll("button")
    .find((b) => b.text() === "Close now")!
    .trigger("click");
  expect(view.emitted("choose")).toEqual([["keep"], ["wait"], ["close"]]);
});

it("explains why an exchange cannot finish and removes waiting if status becomes unavailable", async () => {
  const view = mount(SyncCloseDialog, {
    props: {
      phase: "choice",
      exchange: { ...exchange, phase: "checking" },
      unavailable: false,
    },
  });
  expect(view.get("h2").text()).toBe(t("syncClose.exchangePending"));
  expect(view.get('[role="status"]').text()).toBe(
    t("syncClose.exchangeChecking"),
  );
  for (const [phase, message] of [
    ["signInRequired", "syncClose.exchangeSignIn"],
    ["reconciliationRequired", "syncClose.exchangeReview"],
    ["paused", "syncClose.exchangePaused"],
    ["localStorageFull", "syncExchange.localStorageFull"],
    ["connectionFailed", "syncExchange.connectionFailed"],
    ["uploadUnconfirmed", "syncExchange.uploadUnconfirmed"],
    ["downloadInvalid", "syncExchange.downloadInvalid"],
    ["pluginManifestUnreadable", "syncExchange.pluginManifestUnreadable"],
    ["updateRequired", "syncExchange.updateRequired"],
  ] as const) {
    await view.setProps({ phase: "waiting", exchange: { ...exchange, phase } });
    expect(view.get('[role="status"]').text()).toBe(t(message));
  }
  await view.setProps({ phase: "choice", unavailable: true });
  expect(view.get("h2").text()).toBe(t("syncClose.checkUnavailable"));
  expect(view.text()).not.toContain("Keep waiting");
  await view.get("button").trigger("click");
  expect(view.emitted("choose")).toEqual([["keep"]]);
});

it.each([
  ["overview", "turn-on-sync"],
  ["activity", "check-sync-status"],
  ["interrupted", "turn-on-sync"],
  ["devices", "connect-another-device"],
  ["recovery", "recovery-key"],
  ["management", "manage-synchronization"],
  ["restart", "recover-synchronization"],
] as const)(
  "opens the %s guide section and closes help",
  async (topic, section) => {
    const view = mount(SyncSettingsHelp, {
      attachTo: document.body,
      props: { topic },
    });
    const trigger = view.get("button");
    await trigger.trigger("click");
    await view
      .findAll("button")
      .find((b) => b.text() === "Read the user guide")!
      .trigger("click");
    expect(trigger.attributes("aria-expanded")).toBe("false");
    expect(view.emitted("navigate")).toEqual([
      [
        {
          kind: "view",
          viewId: "user-guide",
          contentId: `synchronize-a-workspace#${section}`,
        },
      ],
    ]);
  },
);

it("shows the linked account in device help and offers restart only when enabled", async () => {
  const view = mount(SyncSettingsHelp, {
    attachTo: document.body,
    props: { topic: "devices", email: "owner@example.test" },
  });
  await view.get("button").trigger("click");
  expect(view.text()).toContain("owner@example.test");
  expect(view.text()).not.toContain(t("syncRestart.action"));
  await view.setProps({ topic: "restart", restart: true });
  await view
    .findAll("button")
    .find((b) => b.text() === t("syncRestart.action"))!
    .trigger("click");
  expect(view.emitted("restart")).toEqual([[]]);
  expect(view.get("button").attributes("aria-expanded")).toBe("false");
});
