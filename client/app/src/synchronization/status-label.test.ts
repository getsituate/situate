import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { initialFormats, setPreferences } from "@situate/localization";
import { deviceLabel, workspaceLabel } from "./display-names";
import {
  exchangeNeedsAttention,
  integratedTime,
  type ExchangeStatus,
} from "./exchange-status";
import { syncStatusLabel } from "./status-label";

const quiet: ExchangeStatus = {
  bindingId: "garden",
  phase: "quiet",
  checkId: 1,
  knownPending: false,
  lastIntegratedAt: Date.UTC(2026, 0, 1),
};
const linked = { status: "linked", transfer: null, exchange: quiet } as const;

beforeEach(() => {
  vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false);
  setPreferences({ language: "en", formats: initialFormats("en") });
});
afterEach(() => {
  vi.unstubAllGlobals();
});

it("reports a quiet workspace as current only with a valid integration and no pending changes", () => {
  expect(syncStatusLabel(linked)).toBe("Up to date");
  expect(integratedTime(quiet)?.toISOString()).toBe("2026-01-01T00:00:00.000Z");
  expect(
    syncStatusLabel({ ...linked, exchange: { ...quiet, knownPending: true } }),
  ).toBe("Changes pending");
  for (const lastIntegratedAt of [null, 0, 1.5, Number.MAX_SAFE_INTEGER]) {
    const exchange = { ...quiet, lastIntegratedAt };
    expect(integratedTime(exchange)).toBeNull();
    expect(syncStatusLabel({ ...linked, exchange })).toBe(
      "Synchronization is on",
    );
  }
});

it.each([
  ["checking", "Checking for changes", false],
  ["pending", "Changes pending", false],
  ["paused", "Sync stopped on this device", false],
  ["unavailable", "Synchronization unavailable", false],
  ["pluginManifestUnreadable", "A plugin is blocking sync", true],
  ["updateRequired", "Update Situate to continue syncing", true],
  ["connectionFailed", "Can’t reach the sync service", false],
  ["downloadInvalid", "Couldn’t open synced changes", true],
  ["uploadUnconfirmed", "Upload not confirmed", true],
  ["signInRequired", "Sign in to continue syncing", true],
  ["reconciliationRequired", "Changes need review", true],
  ["serviceStorageFull", "Sync couldn’t finish", true],
  ["localStorageFull", "Sync couldn’t finish", true],
  ["snapshotTooLarge", "Sync couldn’t finish", true],
] as const)(
  "shows the runtime status and attention state for %s",
  (phase, label, attention) => {
    const exchange = { ...quiet, phase };
    expect(syncStatusLabel({ ...linked, exchange })).toBe(label);
    expect(exchangeNeedsAttention(exchange)).toBe(attention);
  },
);

it("distinguishes a lost previous connection from a temporary outage", () => {
  const exchange: ExchangeStatus = {
    ...quiet,
    phase: "unavailable",
    reason: "accountDeleted",
  };
  expect(exchangeNeedsAttention(exchange)).toBe(true);
  expect(syncStatusLabel({ ...linked, exchange })).toBe(
    "Previous synchronization unavailable",
  );
  expect(syncStatusLabel({ ...linked, status: "previousUnavailable" })).toBe(
    "Previous synchronization unavailable",
  );
});

it("prioritizes an unfinished upload over the last exchange", () => {
  expect(
    syncStatusLabel({
      ...linked,
      transfer: { state: "working", progress: null },
    }),
  ).toBe("Uploading");
  expect(
    syncStatusLabel({
      ...linked,
      transfer: { state: "attention", progress: null, capacity: false },
    }),
  ).toBe("Upload interrupted");
});

it.each([
  ["local", "Sync is off on this device"],
  ["pending", "Setup incomplete"],
  ["published", "First upload complete"],
  ["linked", "Synchronization is on"],
] as const)(
  "uses setup status %s until the first exchange",
  (status, label) => {
    expect(syncStatusLabel({ status, transfer: null })).toBe(label);
  },
);

it("keeps workspace and device names separate and never substitutes unknown IDs", () => {
  const names = {
    workspaceNames: { a: "Garden" },
    deviceNames: { a: "Laptop" },
  };
  expect(workspaceLabel("a", names)).toBe("Garden");
  expect(deviceLabel("a", names)).toBe("Laptop");
  expect(workspaceLabel("unknown", names)).toBe("Unnamed workspace");
  expect(deviceLabel("unknown")).toBe("Unnamed device");
});
