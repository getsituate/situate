import type { Page } from "@playwright/test";
import type { ExchangeStatus } from "../../src/synchronization/exchange-status";
import { expect, test } from "./test";
import {
  garden,
  iosGarden,
  iosShellState,
  shellState,
  workspaceFixture,
} from "./workspace-fixture";

type UploadOutcome = boolean | "fileHistoryUnavailable" | "snapshotTooLarge";

const email = "tester@example.test";
const key = "SYNTHETIC-RECOVERY-KEY";
const confirmationId = "209b77ce-c741-441b-901a-403ae2144d1f";
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function settings(
  page: Page,
  optedIn: boolean,
  available: boolean,
  initialStatus = "local",
  syncCloseUnavailable = false,
  language: "en" | "de" = "en",
) {
  await page.setViewportSize({ width: 1360, height: 820 });
  await workspaceFixture(page, shellState, {
    syncCloseUnavailable,
    ...(language === "de" && {
      localization: {
        language,
        formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
        writable: true,
      },
    }),
  });
  await page.addInitScript(
    ({ available, optedIn, key, confirmationId, initialStatus }) => {
      let status = initialStatus;
      let failedUpload = false;
      const progressValue = { uploaded: 12_000_000, total: 12_000_000 };
      let transfer: {
        state: string;
        progress: typeof progressValue;
        capacity?: boolean;
      } | null = null;
      Reflect.set(window, "__syncPilotPreference", () => optedIn);
      Reflect.set(
        window,
        "__syncAccountInvoke",
        (request: { action: string }) => {
          if (request.action !== "session")
            throw new Error("Unexpected account request");
          return { kind: "session", hasSavedSession: true };
        },
      );
      Reflect.set(
        window,
        "__syncSetupInvoke",
        (
          { request }: { request: { action: string; confirmationId?: string } },
          published: () => void,
          update: (value: typeof transfer) => void,
        ) => {
          switch (request.action) {
            case "status":
              return {
                kind: "status",
                status: available ? status : null,
                transfer,
              };
            case "prepare":
              status = "pending";
              return failedUpload
                ? { kind: "resume" }
                : { kind: "key", key, confirmationId };
            case "cancel":
              return { kind: "cancelled" };
            case "startUpload":
            case "resumeUpload":
              if (
                request.action === "startUpload" &&
                request.confirmationId !== confirmationId
              )
                throw new Error("Missing confirmation for the displayed key");
              transfer = { state: "working", progress: progressValue };
              update(transfer);
              return new Promise((resolve, reject) => {
                Reflect.set(
                  window,
                  "__finishSetupUpload",
                  (outcome: UploadOutcome) => {
                    if (outcome === true) {
                      status = "published";
                      transfer = null;
                      update(transfer);
                      published();
                      resolve({ kind: "published" });
                    } else {
                      failedUpload = true;
                      transfer = {
                        state: "attention",
                        progress: progressValue,
                        capacity: false,
                      };
                      update(transfer);
                      if (outcome === "snapshotTooLarge")
                        reject("syncExchange.snapshotTooLarge");
                      else
                        reject(
                          outcome === "fileHistoryUnavailable"
                            ? "syncSetup.fileHistoryUnavailable"
                            : "syncSetup.uploadUnconfirmed",
                        );
                    }
                  },
                );
              });
            default:
              throw new Error("Unexpected setup request");
          }
        },
      );
    },
    { available, optedIn, key, confirmationId, initialStatus },
  );
  await page.goto("/");
  await button(page, language === "de" ? "Einstellungen" : "Settings").click();
  await expect(
    page.getByRole("navigation", {
      name: language === "de" ? "Einstellungsbereiche" : "Settings categories",
    }),
  ).toBeVisible();
}

async function useAccount(page: Page, start: string) {
  await button(page, start).click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Sign in").click();
}

async function actions(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { request: { action: string } };
      }[]
    )
      .filter(({ command }) => command === "workspace_sync_setup")
      .map(({ args }) => args.request.action),
  );
}

async function finish(page: Page, outcome: UploadOutcome) {
  await page.evaluate(
    (result) => Reflect.get(window, "__finishSetupUpload")(result),
    outcome,
  );
}

test.use({ localizationMode: "real" });

async function startUpload(page: Page) {
  await settings(page, true, true);
  await button(page, "Synchronization").click();
  await useAccount(page, "Set up synchronization");
  await page
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await button(page, "Start upload").click();
  await expect(
    page.getByRole("progressbar", { name: "Upload progress" }),
  ).toHaveAttribute("aria-valuenow", "12000000");
}

async function requestClose(page: Page) {
  await button(page, "Workspace menu").click();
  await page.getByRole("menuitem", { name: "Close workspace" }).click();
  await expect(
    page.getByRole("dialog", {
      name: "Getting your workspace ready to close…",
    }),
  ).toBeVisible();
}

async function closes(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { action?: string; closeWithPendingSync?: boolean };
      }[]
    )
      .filter(
        ({ command, args }) =>
          command === "workspace_action" && args.action === "close",
      )
      .map(({ args }) => args.closeWithPendingSync ?? false),
  );
}

test("iOS closes a pending workspace from the chooser after its own check completes", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const current = {
    id: "ios-documents:Reading room",
    name: "Reading room",
    display: "Documents — Situate/Reading room",
  };
  await workspaceFixture(page, {
    ...iosShellState,
    current,
    known: [current, iosGarden],
    open: [current, iosGarden],
  });
  await page.addInitScript(() => {
    let checked = false;
    Reflect.set(window, "__syncPilotPreference", () => true);
    Reflect.set(window, "__syncSetupInvoke", () => ({
      kind: "status",
      status: "linked",
    }));
    Reflect.set(
      window,
      "__syncRuntimeInvoke",
      ({ scope, request }: { scope: string; request: { action: string } }) => {
        if (request.action === "syncForClose") checked = true;
        return {
          scope,
          status: {
            bindingId: "garden",
            phase: checked ? "quiet" : "pending",
            checkId: checked ? 7 : null,
            lastIntegratedAt: checked ? 1234 : null,
            knownPending: !checked,
          },
        };
      },
    );
  });
  await page.goto("/");
  await button(page, "Open navigation").click();
  await button(page, "Workspace menu").click();
  await page
    .getByRole("menuitem", { name: "Create or open workspace…" })
    .click();
  await button(page, "Actions for Garden notes").click();
  await page.getByRole("menuitem", { name: "Close workspace" }).click();
  await expect.poll(() => closes(page)).toEqual([false]);
  await expect(button(page, "Actions for Reading room")).toBeVisible();
  expect(await page.evaluate(() => Reflect.get(window, "__ipcCalls"))).toEqual(
    expect.arrayContaining([
      expect.objectContaining({
        command: "workspace_sync_runtime",
        args: { scope: iosGarden.id, request: { action: "syncForClose" } },
      }),
      expect.objectContaining({
        command: "ai_prepare_close",
        args: { scope: iosGarden.id },
      }),
      expect.objectContaining({
        command: "workspace_action",
        args: expect.objectContaining({ action: "close", id: iosGarden.id }),
      }),
    ]),
  );
});

for (const local of [true, false]) {
  test(`iOS sync setup is ${local ? "available in Documents" : "hidden in a provider folder"}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const workspace = local ? iosGarden : { ...iosGarden, id: "ios:external" };
    await workspaceFixture(page, {
      ...iosShellState,
      known: [workspace],
      open: [workspace],
      current: workspace,
    });
    await page.addInitScript(() => {
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(window, "__syncSetupInvoke", () => ({
        kind: "status",
        status: "local",
      }));
    });
    await page.goto("/");
    await button(page, "Open navigation").click();
    await button(page, "Settings").click();
    await expect(
      page.getByRole("navigation", { name: "Settings categories" }),
    ).toBeVisible();
    if (local) {
      await button(page, "Synchronization").click();
      await expect(button(page, "Set up synchronization")).toBeVisible();
    } else {
      await expect(button(page, "Synchronization")).toHaveCount(0);
      expect(await actions(page)).toEqual([]);
    }
  });
}

for (const outcome of ["available", "closed", "busy"] as const) {
  test(`requests pairing references after first publication (${outcome})`, async ({
    page,
  }) => {
    await startUpload(page);
    await page.evaluate((outcome) => {
      Reflect.set(window, "__syncPairingInvoke", () => {
        if (outcome === "closed") throw "syncPairing.closed";
        if (outcome === "busy") throw "syncPairing.referencesBusy";
        return {
          kind: "references",
          copy: "f73f286f-a4c5-4470-9c94-4aae1c3d77ff",
          device: "c1c6bda8-965d-4c85-8113-f11f88ba8707",
        };
      });
      Reflect.set(
        window,
        "__syncRuntimeInvoke",
        (
          { scope }: { scope: string },
          emit: (name: string, value: unknown) => void,
        ) => {
          const status = {
            bindingId: "209b77ce-c741-441b-901a-403ae2144d1f",
            phase: "checking",
            checkId: null,
            lastIntegratedAt: null,
            knownPending: false,
          };
          Reflect.set(window, "__finishSyncCheck", () => {
            emit("workspace-sync-runtime-changed", {
              scope,
              status: {
                ...status,
                phase: "quiet",
                lastIntegratedAt: 1700000000000,
              },
            });
          });
          return { scope, status };
        },
      );
    }, outcome);
    const references = page.getByRole("heading", {
      name: "Connect another device",
    });
    await expect(references).toHaveCount(0);
    await finish(page, true);
    await expect(
      page.getByRole("heading", { name: "Checking for changes" }),
    ).toBeVisible();
    const requests = () =>
      page.evaluate(() =>
        Reflect.get(window, "__ipcCalls")
          .filter(
            ({ command }: { command: string }) => command === "sync_pairing",
          )
          .map(({ args }: { args: { request: unknown } }) => args.request),
      );
    await expect
      .poll(requests)
      .toEqual([{ action: "references", scope: garden.id }]);
    if (outcome === "busy") {
      await expect(
        page
          .getByRole("alert")
          .filter({ hasText: "Couldn’t load the names yet." }),
      ).toBeVisible();
      await button(page, "Dismiss").click();
    }
    await page.evaluate(() => Reflect.get(window, "__finishSyncCheck")());
    await expect(
      page.getByRole("heading", { name: "Up to date" }),
    ).toBeVisible();
    await expect(references).toHaveCount(outcome === "available" ? 1 : 0);
    expect(await requests()).toEqual([
      { action: "references", scope: garden.id },
    ]);
  });
}

test("setup offers saved accounts as rows and uploads only for the chosen address @visual-desktop", async ({
  page,
  browserName,
  visual,
}) => {
  const personal = "personal@example.test";
  const work = "work@example.test";
  await page.addInitScript(
    (emails) => {
      Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
        kind: "savedAccounts",
        emails,
      }));
    },
    [personal, work],
  );
  await settings(page, true, true);
  await button(page, "Synchronization").click();
  const start = button(page, "Set up synchronization");
  await start.click();
  const choice = page.getByRole("dialog", { name: "Choose an account" });
  await expect(choice.getByRole("heading")).toBeFocused();
  await expect(choice.getByRole("listitem")).toHaveCount(2);
  await expect(button(page, "Add another account")).toBeVisible();
  await visual.capture("sync.choose-account");
  await choice.getByRole("button", { name: "Close", exact: true }).click();
  await expect(start).toBeFocused();
  expect(await actions(page)).not.toContain("prepare");
  await start.click();
  await button(page, "Add another account").click();
  await expect(
    page.getByRole("textbox", { name: "Email address" }),
  ).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(start).toBeFocused();
  await start.click();
  await button(page, personal).press(
    browserName === "webkit" ? "Alt+Tab" : "Tab",
  );
  await expect(button(page, work)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toContainText(work);
  expect(await actions(page)).not.toContain("startUpload");
  await page
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await button(page, "Start upload").click();
  const card = page.locator(".sync-status-card");
  await expect(card.getByText(work, { exact: true })).toBeVisible();
  await expect(card).not.toContainText(personal);
  await expect(card.getByRole("progressbar")).toBeVisible();
  await finish(page, true);
});

test("the German account chooser keeps long addresses readable in a narrow window", async ({
  page,
}) => {
  const long =
    "a.long.address.for.personal.projects.and.reading.notes@example.test";
  await page.addInitScript(
    (emails) => {
      Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
        kind: "savedAccounts",
        emails,
      }));
    },
    [long, email],
  );
  await settings(page, true, true, "local", false, "de");
  await button(page, "Synchronisierung").click();
  await page.setViewportSize({ width: 320, height: 600 });
  const start = button(page, "Synchronisierung einrichten");
  await start.click();
  const choice = page.getByRole("dialog", { name: "Konto auswählen" });
  await expect(button(page, long)).toBeInViewport({ ratio: 1 });
  await expect(button(page, "Weiteres Konto hinzufügen")).toBeVisible();
  expect(await choice.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await page.keyboard.press("Escape");
  await expect(start).toBeFocused();
});

test("the cloud shares the upload state and opens the existing settings page", async ({
  page,
}) => {
  await startUpload(page);
  const cloud = button(page, "Synchronization: Uploading");
  const settings = button(page, "Settings");
  await expect(cloud).toHaveAttribute("aria-haspopup", "menu");
  await page.getByRole("separator", { name: "Resize sidebar" }).press("Home");
  const cloudBounds = await cloud.boundingBox();
  const settingsBounds = await settings.boundingBox();
  expect(cloudBounds && settingsBounds).toBeTruthy();
  expect(cloudBounds!.x).toBeGreaterThan(settingsBounds!.x);
  expect(
    Math.abs(
      cloudBounds!.y +
        cloudBounds!.height / 2 -
        settingsBounds!.y -
        settingsBounds!.height / 2,
    ),
  ).toBeLessThan(2);

  await button(page, "Files").click();
  await cloud.press("ArrowDown");
  const menu = page.getByRole("menu", { name: "Synchronization details" });
  const syncSettings = menu.getByRole("menuitem", {
    name: "Synchronization settings",
  });
  await expect(syncSettings).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(cloud).toBeFocused();
  await cloud.press("Enter");
  await expect(
    menu.getByRole("progressbar", { name: "Upload progress" }),
  ).toHaveAttribute("aria-valuetext", "100% (12 of 12 MB)");
  await syncSettings.click();
  await expect(page.getByRole("heading", { name: "Uploading" })).toBeVisible();
  expect((await actions(page)).filter((action) => action === "status")).toEqual(
    ["status"],
  );

  await button(page, "Files").click();
  await finish(page, false);
  const interrupted = button(page, "Synchronization: Upload interrupted");
  await expect(interrupted).not.toHaveAttribute("aria-haspopup");
  await interrupted.click();
  await expect(button(page, "Continue setup")).toBeVisible();
  await expect(
    page.getByRole("progressbar", { name: "Upload progress" }),
  ).toHaveAttribute("aria-valuenow", "12000000");
});

test("the narrow workspace drawer keeps the cloud beside Settings", async ({
  page,
}) => {
  await settings(page, true, true);
  await page.setViewportSize({ width: 820, height: 680 });
  await button(page, "Open navigation").click();
  const drawer = page.getByRole("dialog", { name: "Workspace navigation" });
  const cloud = drawer.getByRole("button", {
    name: "Synchronization: Sync is off on this device",
  });
  await expect(
    drawer.getByRole("button", { name: "Settings", exact: true }),
  ).toBeVisible();
  await cloud.click();
  await drawer
    .getByRole("menuitem", { name: "Synchronization settings" })
    .click();
  await expect(drawer).not.toBeVisible();
  await expect(
    page.getByRole("heading", { name: "Sync is off on this device" }),
  ).toBeVisible();
});

test("storage blocks mark synchronization but only the requested check opens an error dialog", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const initial: ExchangeStatus = {
      bindingId: "429debbc-9aba-4f82-84c6-775f8abec96a",
      phase: "serviceStorageFull",
      checkId: null,
      lastIntegratedAt: null,
      knownPending: true,
    };
    let nextCheckId = 1;
    Reflect.set(
      window,
      "__syncRuntimeInvoke",
      (
        { scope, request }: { scope: string; request: { action: string } },
        emit: (name: string, payload: unknown) => void,
      ) => {
        if (request.action !== "syncNow") return { scope, status: initial };
        const checkId = nextCheckId++;
        const status = { ...initial, phase: "checking", checkId };
        return new Promise((resolve) => {
          Reflect.set(window, "__replyToCheck", () =>
            resolve({ scope, status }),
          );
          Reflect.set(
            window,
            "__reportCheck",
            (phase: ExchangeStatus["phase"], id: number, otherScope: boolean) =>
              emit("workspace-sync-runtime-changed", {
                scope: otherScope ? `${scope}-other` : scope,
                status: { ...initial, phase, checkId: id },
              }),
          );
        });
      },
    );
  });
  const report = (
    phase: ExchangeStatus["phase"],
    id: number,
    otherScope = false,
  ) =>
    page.evaluate(
      ([phase, id, otherScope]) =>
        Reflect.get(window, "__reportCheck")(phase, id, otherScope),
      [phase, id, otherScope] as const,
    );
  const reply = () =>
    page.evaluate(() => Reflect.get(window, "__replyToCheck")());
  await settings(page, true, true, "linked");
  const indicator = button(page, "Synchronization: Sync couldn’t finish");
  await expect(indicator).not.toHaveAttribute("aria-haspopup");
  await indicator.click();
  const check = button(page, "Check again");
  const error = page.getByRole("dialog", {
    name: "Action could not be completed",
  });
  await expect(check).toBeEnabled();
  await expect(error).toHaveCount(0);

  await check.click();
  await report("checking", 1);
  await expect(indicator).toHaveCount(0);
  await report("serviceStorageFull", 1, true);
  await expect(indicator).toHaveCount(0);
  await report("serviceStorageFull", 1);
  await expect(indicator).toBeVisible();
  await expect(error).toHaveCount(0);
  await reply();
  await expect(error).toContainText("Your sync storage is full.");
  await error.getByRole("button").click();
  await report("serviceStorageFull", 1);
  await expect(error).toHaveCount(0);

  await check.click();
  await reply();
  await report("localStorageFull", 1);
  await expect(error).toHaveCount(0);
  await report("localStorageFull", 2);
  await expect(error).toContainText("This device ran out of space");
  await error.getByRole("button").click();

  await check.click();
  await report("checking", 4);
  await expect(indicator).toHaveCount(0);
  await report("serviceStorageFull", 3);
  await expect(indicator).toBeVisible();
  await reply();
  await expect(check).toBeEnabled();
  await expect(error).toHaveCount(0);
});

test("a blocked plugin shows the last sync and lets the user review a report without workspace details", async ({
  page,
}) => {
  const id = "c243306c-af11-493c-9671-6135df741db6";
  await page.addInitScript((id) => {
    const status: ExchangeStatus = {
      bindingId: "429debbc-9aba-4f82-84c6-775f8abec96a",
      phase: "pluginManifestUnreadable",
      checkId: null,
      knownPending: true,
      lastIntegratedAt: Date.UTC(2026, 8, 1, 7),
      problem: {
        id,
        stage: "sync_reconstruct",
        code: "invalid_plugin_manifest",
        failedChecks: 1,
        firstAt: Date.UTC(2026, 8, 1, 8),
        lastAt: Date.UTC(2026, 8, 1, 8),
        version: "2026.12.42",
        platform: "macos",
      },
    };
    Reflect.set(
      window,
      "__syncRuntimeInvoke",
      ({ scope }: { scope: string }) => ({ scope, status }),
    );
  }, id);
  await settings(page, true, true, "linked");
  await button(page, "Synchronization: A plugin is blocking sync").click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator(".sync-time time")).toHaveAttribute(
    "datetime",
    "2026-09-01T07:00:00.000Z",
  );
  await page.getByText("Technical details", { exact: true }).click();
  await expect(page.getByText(id, { exact: false })).toBeVisible();
  await button(page, "Report a problem").click();
  const report = page.getByRole("dialog", { name: "Review problem report" });
  await report.getByText("Technical details", { exact: true }).click();
  await expect(report).toContainText("invalid_plugin_manifest");
  await expect(report).not.toContainText(id);
  await expect(report).not.toContainText(email);
  await expect(report).not.toContainText(garden.display);
  await button(page, "Keep working").click();
  await expect(button(page, "Report a problem")).toBeFocused();
});

test("background retries keep diagnostics open and preserve the report return target", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const status: ExchangeStatus = {
      bindingId: "429debbc-9aba-4f82-84c6-775f8abec96a",
      phase: "connectionFailed",
      checkId: null,
      knownPending: false,
      lastIntegratedAt: null,
      problem: {
        id: "c243306c-af11-493c-9671-6135df741db6",
        stage: "sync_log",
        code: "timeout",
        failedChecks: 1,
        firstAt: Date.UTC(2026, 8, 1, 8),
        lastAt: Date.UTC(2026, 8, 1, 8),
        version: "2026.12.42",
        platform: "macos",
      },
    };
    Reflect.set(
      window,
      "__syncRuntimeInvoke",
      (
        { scope }: { scope: string },
        emit: (name: string, payload: unknown) => void,
      ) => {
        Reflect.set(window, "__retrySync", (failedChecks: number) => {
          emit("workspace-sync-runtime-changed", {
            scope,
            status: { ...status, problem: { ...status.problem, failedChecks } },
          });
        });
        return { scope, status };
      },
    );
  });
  const retry = (count: number) =>
    page.evaluate((count) => Reflect.get(window, "__retrySync")(count), count);
  await settings(page, true, true, "linked");
  await button(page, "Synchronization").click();
  await page.getByText("Technical details", { exact: true }).click();
  const copy = button(page, "Copy diagnostics");
  await copy.focus();
  await retry(2);
  await expect(
    page.getByText("Failed checks: 2", { exact: false }),
  ).toBeVisible();
  await expect(copy).toBeFocused();
  await button(page, "Report a problem").click();
  const report = page.getByRole("dialog", { name: "Review problem report" });
  await expect(report).toBeVisible();
  await retry(3);
  await button(page, "Keep working").click();
  await expect(button(page, "Report a problem")).toBeFocused();
  await expect(
    page.getByText("Failed checks: 3", { exact: false }),
  ).toBeVisible();
});

test("an open close prompt closes automatically when its own native check finishes", async ({
  page,
}) => {
  const initial: ExchangeStatus = {
    bindingId: "429debbc-9aba-4f82-84c6-775f8abec96a",
    phase: "unavailable",
    checkId: null,
    lastIntegratedAt: null,
    knownPending: true,
  };
  await page.addInitScript((initial) => {
    let status = initial;
    Reflect.set(
      window,
      "__syncRuntimeInvoke",
      (
        { scope, request }: { scope: string; request: { action: string } },
        emit: (name: string, payload: unknown) => void,
      ) => {
        Reflect.set(
          window,
          "__setExchangeState",
          (update: Partial<ExchangeStatus>) => {
            status = { ...status, ...update };
            emit("workspace-sync-runtime-changed", { scope, status });
          },
        );
        if (request.action === "syncNow") {
          status = { ...status, phase: "checking", checkId: 7 };
          emit("workspace-sync-runtime-changed", { scope, status });
        }
        return { scope, status };
      },
    );
  }, initial);
  const update = (patch: Partial<ExchangeStatus>) =>
    page.evaluate(
      (patch) => Reflect.get(window, "__setExchangeState")(patch),
      patch,
    );
  await settings(page, true, true, "linked");
  const unavailable = button(
    page,
    "Synchronization: Synchronization unavailable",
  );
  await expect(unavailable).toHaveAttribute("aria-haspopup", "menu");
  await unavailable.click();
  const details = page.getByRole("menu", { name: "Synchronization details" });
  await expect(details.locator("time")).toHaveCount(0);
  await expect(details).not.toContainText("Last synced");
  const time = Date.UTC(2026, 9, 15, 10, 12);
  await update({ lastIntegratedAt: time });
  await expect(details.locator("time")).toHaveAttribute(
    "datetime",
    "2026-10-15T10:12:00.000Z",
  );
  await page.keyboard.press("Escape");
  await page.clock.install();
  await requestClose(page);
  await page.clock.fastForward(3100);
  const prompt = page.getByRole("dialog", {
    name: "Some changes haven’t synced yet",
  });
  await expect(
    prompt.getByRole("button", { name: "Keep waiting" }),
  ).toBeVisible();
  await update({ phase: "quiet", checkId: 6, knownPending: false });
  await expect(prompt).toBeVisible();
  expect(await closes(page)).toEqual([]);
  await update({ phase: "quiet", checkId: 7, knownPending: false });
  await expect.poll(() => closes(page)).toEqual([false]);
  await expect(prompt).toBeHidden();
  await expect(
    page.getByRole("dialog", { name: "Ready to close" }),
  ).toHaveCount(0);
});

test("preserved conflict versions can be dismissed without pausing synchronization", async ({
  page,
}) => {
  await page.addInitScript(() => {
    let noticeId: string | undefined = "first";
    Reflect.set(
      window,
      "__syncRuntimeInvoke",
      (
        {
          scope,
          request,
        }: { scope: string; request: { action: string; id?: string } },
        emit: (name: string, payload: unknown) => void,
      ) => {
        const reply = () => ({
          scope,
          status: {
            bindingId: "429debbc-9aba-4f82-84c6-775f8abec96a",
            phase: "quiet",
            checkId: null,
            lastIntegratedAt: 1700000000000,
            knownPending: false,
            conflictNoticeId: noticeId,
          },
          preservedFiles: noticeId
            ? [{ primary: "Garden.md", copy: "Garden (Conflict copy).md" }]
            : [],
        });
        const notify = () => emit("workspace-sync-runtime-changed", reply());
        Reflect.set(window, "__nextConflict", () => {
          noticeId = "second";
          notify();
        });
        if (
          request.action === "dismissConflictNotice" &&
          request.id === noticeId
        ) {
          noticeId = undefined;
          notify();
        }
        return reply();
      },
    );
  });
  await settings(page, true, true, "linked");
  await button(page, "Synchronization").click();
  const pair = page.getByText("Garden.md and Garden (Conflict copy).md");
  const dismiss = button(page, "Dismiss conflict copy notice");
  await expect(pair).toBeVisible();
  await dismiss.focus();
  await page.keyboard.press("Enter");
  await expect(pair).toBeHidden();
  await expect(dismiss).toHaveCount(0);
  await expect(page.locator(".sync-status-card h3").first()).toBeFocused();
  await expect(button(page, "Stop syncing on this device")).toBeVisible();
  await button(page, "Appearance").click();
  await button(page, "Synchronization").click();
  await expect(pair).toBeHidden();
  await page.evaluate(() => Reflect.get(window, "__nextConflict")());
  await expect(pair).toBeVisible();
  await dismiss.click();
  await expect(pair).toBeHidden();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("a paused workspace opens synchronization settings without a setup reply", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Reflect.set(
      window,
      "__syncRuntimeInvoke",
      ({ scope }: { scope: string }) => ({
        scope,
        status: {
          bindingId: "209b77ce-c741-441b-901a-403ae2144d1f",
          phase: "paused",
          checkId: null,
          lastIntegratedAt: 1700000000000,
          knownPending: false,
        },
      }),
    );
  });
  await settings(page, true, false);
  await button(page, "Synchronization").click();
  await expect(
    page.getByRole("heading", { name: "Sync stopped on this device" }),
  ).toBeVisible();
  await expect(
    button(page, "Synchronization: Sync stopped on this device"),
  ).toBeVisible();
  await expect(button(page, "Set up synchronization")).toHaveCount(0);
});

test("stopping synchronization keeps pending work without waiting on close", async ({
  page,
}) => {
  await page.addInitScript(() => {
    let status: ExchangeStatus = {
      bindingId: "429debbc-9aba-4f82-84c6-775f8abec96a",
      phase: "pending",
      checkId: null,
      lastIntegratedAt: null,
      knownPending: true,
    };
    Reflect.set(
      window,
      "__syncRuntimeInvoke",
      (
        { scope, request }: { scope: string; request: { action: string } },
        emit: (name: string, payload: unknown) => void,
      ) => {
        if (request.action === "pause") {
          status = { ...status, phase: "paused" };
          emit("workspace-sync-runtime-changed", { scope, status });
        }
        if (request.action === "syncNow")
          throw new Error("Unexpected sync check");
        return { scope, status };
      },
    );
  });
  await settings(page, true, true, "linked");
  await button(page, "Synchronization").click();
  const stop = button(page, "Stop syncing on this device");
  await stop.click();
  const confirmation = page.getByRole("dialog", {
    name: "Stop syncing on this device?",
  });
  await expect(confirmation).toContainText(
    "Changes that haven’t synced stay on this device.",
  );
  await confirmation
    .getByRole("button", { name: "Cancel", exact: true })
    .click();
  await expect(stop).toBeVisible();
  await stop.click();
  await confirmation
    .getByRole("button", { name: "Stop syncing", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Sync stopped on this device" }),
  ).toBeVisible();
  await button(page, "Workspace menu").click();
  await page.getByRole("menuitem", { name: "Close workspace" }).click();
  await expect.poll(() => closes(page)).toEqual([false]);
});

test("waiting closes only after the native publication signal", async ({
  page,
}) => {
  await startUpload(page);
  await page.clock.install();
  await requestClose(page);
  await page.clock.fastForward(3100);
  await button(page, "Keep waiting").click();
  await expect(
    page.getByRole("dialog", { name: "Closing when the upload finishes" }),
  ).toBeVisible();
  expect(await closes(page)).toEqual([]);
  await finish(page, true);
  await expect.poll(() => closes(page)).toEqual([false]);
});

test("keep open cancels the close, and close now explicitly retains the pending upload", async ({
  page,
}) => {
  await startUpload(page);
  await page.clock.install();
  await requestClose(page);
  await page.clock.fastForward(3100);
  await button(page, "Keep open").click();
  await expect(page.getByRole("heading", { name: "Uploading" })).toBeVisible();
  expect(await closes(page)).toEqual([]);
  await finish(page, false);
  await button(page, "Dismiss").click();
  await requestClose(page);
  await page.clock.fastForward(3100);
  await expect(
    page.getByRole("dialog", { name: "First upload is still pending" }),
  ).toContainText("Your changes stay on this device", { ignoreCase: true });
  await button(page, "Close now").click();
  await expect.poll(() => closes(page)).toEqual([true]);
});

test("an unavailable sync check still lets the user close the workspace", async ({
  page,
}) => {
  await settings(page, true, true, "pending", true);
  const request = async () => {
    await button(page, "Workspace menu").click();
    await page.getByRole("menuitem", { name: "Close workspace" }).click();
  };
  const choice = page.getByRole("dialog", {
    name: "Couldn’t check synchronization",
  });
  await request();
  await expect(choice).toContainText("your changes stay on this device", {
    ignoreCase: true,
  });
  await expect(button(page, "Keep waiting")).toHaveCount(0);
  await button(page, "Keep open").click();
  await expect(choice).toHaveCount(0);
  expect(await closes(page)).toEqual([false]);

  await request();
  await choice.getByRole("button", { name: "Close now" }).click();
  await expect.poll(() => closes(page)).toEqual([false, false, true]);
  await expect(
    page.getByRole("navigation", { name: "Settings categories" }),
  ).toHaveCount(0);
});

for (const [label, optedIn, available] of [
  ["opted out", false, true],
  ["without a native setup service", true, false],
] as const) {
  test(`workspace synchronization is hidden ${label}`, async ({ page }) => {
    await settings(page, optedIn, available);
    if (optedIn) await expect.poll(() => actions(page)).toContain("status");
    await expect(button(page, "Synchronization")).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: /^Synchronization:/ }),
    ).toHaveCount(0);
  });
}

test("closing the recovery key dialog does not authorize an upload", async ({
  page,
}) => {
  await settings(page, true, true);
  await page.setViewportSize({ width: 840, height: 600 });
  await button(page, "Synchronization").click();
  await useAccount(page, "Set up synchronization");
  const dialog = page.getByRole("dialog", { name: "Save a recovery key" });
  await dialog
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText(key)).toHaveCount(0);
  await expect(button(page, "Continue setup")).toBeFocused();
  expect(await actions(page)).toEqual(["status", "prepare", "cancel"]);
});

test("an attached copy is not offered a second setup", async ({ page }) => {
  await settings(page, true, true, "linked");
  await button(page, "Synchronization").click();
  await expect(
    page.getByRole("heading", { name: "Synchronization is on" }),
  ).toBeVisible();
  await expect(button(page, "Set up synchronization")).toHaveCount(0);
  await expect(button(page, "Continue setup")).toHaveCount(0);
});

test("an unexpected setup failure opens the shared report flow without private details or an automatic retry", async ({
  page,
}) => {
  await settings(page, true, true);
  await button(page, "Synchronization").click();
  await page.evaluate(() => {
    const setup = Reflect.get(window, "__syncSetupInvoke");
    let attempts = 0;
    Reflect.set(
      window,
      "__syncSetupInvoke",
      (args: { request: { action: string } }) => {
        if (args.request.action === "prepare") {
          attempts++;
          throw attempts === 1
            ? "syncSetup.prepareFailed"
            : "PRIVATE_FAILURE /private/path";
        }
        return setup(args);
      },
    );
  });
  const action = "Set up synchronization";
  await useAccount(page, action);
  const failure = page.getByRole("dialog", {
    name: "Oops. Something went wrong.",
  });
  await expect(failure).toContainText(
    "Situate couldn’t finish setting up synchronization. You can still work locally.",
  );
  await expect(page.getByRole("dialog")).toHaveCount(1);
  await button(page, "Report a problem").click();
  const report = page.getByRole("dialog", { name: "Review problem report" });
  await report.getByText("Technical details", { exact: true }).click();
  await expect(report).toContainText("Code: syncSetup.prepareFailed");
  await expect(report).not.toContainText(email);
  await expect(report).not.toContainText(garden.display);
  await button(page, "Keep working").click();
  await expect(button(page, action)).toBeFocused();
  expect((await actions(page)).filter((a) => a === "prepare")).toHaveLength(1);
  await useAccount(page, action);
  await expect(failure).toBeVisible();
  await button(page, "Report a problem").click();
  await report.getByText("Technical details", { exact: true }).click();
  await expect(report).not.toContainText("PRIVATE_FAILURE");
  await expect(report).not.toContainText("/private/path");
  await expect(report).toContainText("Code: syncSetup.prepareFailed");
  expect(await actions(page)).not.toContain("startUpload");
});

test("a lost connection during setup gives a concrete next step", async ({
  page,
}) => {
  await settings(page, true, true);
  await button(page, "Synchronization").click();
  await page.evaluate(() => {
    const setup = Reflect.get(window, "__syncSetupInvoke");
    Reflect.set(
      window,
      "__syncSetupInvoke",
      (args: { request: { action: string } }) => {
        if (args.request.action === "prepare")
          throw "syncSetup.connectionFailed";
        return setup(args);
      },
    );
  });
  await useAccount(page, "Set up synchronization");
  await expect(page.getByRole("alert")).toHaveText(
    "Couldn’t reach the sync service. Check your connection and try again.",
  );
  await button(page, "Dismiss").click();
  await expect(button(page, "Set up synchronization")).toBeFocused();
});

test("distinguishes an oversized update from an account storage failure", async ({
  page,
}) => {
  await startUpload(page);
  await finish(page, "snapshotTooLarge");
  const dialog = page.getByRole("dialog", {
    name: "Action could not be completed",
  });
  await expect(dialog).toContainText(
    "too much data to sync this workspace in one update",
  );
  await expect(dialog).not.toContainText("available storage");
  await button(page, "Dismiss").click();
  await expect(button(page, "Continue setup")).toBeVisible();
});

test("explains a file history failure without claiming that the upload completed", async ({
  page,
}) => {
  await startUpload(page);
  await finish(page, "fileHistoryUnavailable");
  await expect(
    page.getByRole("dialog", { name: "Action could not be completed" }),
  ).toContainText("Situate could not verify the file history for upload.");
  await button(page, "Report a problem").click();
  const report = page.getByRole("dialog", { name: "Review problem report" });
  await report.getByText("Technical details", { exact: true }).click();
  await expect(report).toContainText("Code: syncSetup.fileHistoryUnavailable");
  await expect(report).not.toContainText(key);
  await button(page, "Keep working").click();
  await expect(button(page, "Continue setup")).toBeVisible();
  await expect(page.getByText("First upload complete")).toHaveCount(0);
});

test("first upload requires the displayed key, resumes without redisplaying it, and waits for publication", async ({
  page,
}) => {
  await settings(page, true, true);
  await button(page, "Synchronization").click();
  await expect(
    page.getByRole("heading", { name: "Sync is off on this device" }),
  ).toBeVisible();
  await useAccount(page, "Set up synchronization");
  const keyDialog = page.getByRole("dialog", { name: "Save a recovery key" });
  await expect(keyDialog.getByText(key)).toBeVisible();
  await expect(button(page, "Start upload")).toBeDisabled();
  expect(await actions(page)).not.toContain("startUpload");
  await keyDialog
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await button(page, "Start upload").click();
  const progress = page.getByRole("progressbar", { name: "Upload progress" });
  await expect(progress).toHaveAttribute("aria-valuenow", "12000000");
  await expect(page.getByText(key)).toHaveCount(0);
  await expect(page.getByText("First upload complete")).toHaveCount(0);
  await finish(page, false);
  const error = page.getByRole("dialog", {
    name: "Action could not be completed",
  });
  await expect(error).toContainText("Could not confirm the upload.");
  await button(page, "Dismiss").click();
  await expect(
    page.getByRole("heading", { name: "Upload interrupted" }),
  ).toBeVisible();
  await button(page, "About the interrupted upload").click();
  await expect(
    page.getByText(
      "Your files stay on this device. Continue setup to resume the first upload.",
    ),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await useAccount(page, "Continue setup");
  await expect(
    page.getByRole("dialog", { name: "Resume upload" }),
  ).toBeVisible();
  await expect(page.getByText(key)).toHaveCount(0);
  await button(page, "Resume upload").click();
  await expect(progress).toHaveAttribute(
    "aria-valuetext",
    "100% (12 of 12 MB)",
  );
  await expect(
    page.getByText("100% (12 of 12 MB)", { exact: true }),
  ).toBeVisible();
  await button(page, "Appearance").click();
  await expect(progress).toHaveCount(0);
  await finish(page, true);
  await button(page, "Synchronization").click();
  await expect(
    page.getByRole("heading", { name: "First upload complete" }),
  ).toBeVisible();
  await button(page, "Synchronization: First upload complete").click();
  const details = page.getByRole("menu", { name: "Synchronization details" });
  await expect(details).toContainText("First upload complete");
  await expect(details).not.toContainText(/current|last synced/i);
  await expect(details.locator("time")).toHaveCount(0);
  expect(
    (await actions(page)).filter((action) => action.endsWith("Upload")),
  ).toEqual(["startUpload", "resumeUpload"]);
});
