import type { Page } from "@playwright/test";
import { expect, test } from "./test";
import { garden, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const owner = {
  account: "65a12ee6-d0e1-4aba-8e00-ea9500d42fee",
  device: "27ed868a-a1c3-4f4f-9654-78e46015d2ad",
};
const copy = "f73f286f-a4c5-4470-9c94-4aae1c3d77ff";
const other = "4fc216a3-4fa2-4e20-b071-c52b5ca3c27b";
const email = "tester@example.test";
const alternateEmail = "alternate@example.test";
const parent = {
  id: "chosen-parent",
  name: "Documents",
  display: "/Documents",
};
const path = "/Documents/Restored garden";
const button = (page: Page, name: string | RegExp) =>
  page.getByRole("button", { name });

const laptop = "c1c6bda8-965d-4c85-8113-f11f88ba8707";
const desktop = "672f00b5-48a8-4578-9395-111a88ba8707";
const pairingAttempt = "5b45522c-0dd8-4951-9799-5401489c9525";

async function start(
  page: Page,
  pilot = true,
  available = true,
  pairing: boolean | "sameName" = false,
  firstCatalogError?:
    | "syncManagement.busy"
    | "syncRestore.signInAgain"
    | "syncRestore.accessDenied",
  savedAccess?:
    "existing" | "confirmed" | "busy" | "approvalPending" | "approvalExpired",
) {
  await workspaceFixture(
    page,
    {
      ready: true,
      mobile: false,
      known: [garden],
      open: [],
      current: null,
      failures: [],
      error: null,
    },
    { parent },
  );
  await page.addInitScript(
    ({
      owner,
      copy,
      other,
      pilot,
      available,
      pairing,
      firstCatalogError,
      savedAccess,
      alternateEmail,
      pairingAttempt,
      desktop,
      laptop,
    }) => {
      Reflect.set(window, "__syncPilotPreference", () => pilot);
      let hasSavedSession = true;
      Reflect.set(
        window,
        "__syncAccountInvoke",
        (request: { action: string; challengeId?: string; code?: string }) => {
          switch (request.action) {
            case "session":
              return { kind: "session", hasSavedSession };
            case "requestCode":
              return { kind: "codeSent", challengeId: "fresh-challenge" };
            case "verifyCode":
              if (
                request.challengeId !== "fresh-challenge" ||
                request.code !== "731204"
              )
                throw new Error("Expected fresh email proof");
              hasSavedSession = true;
              return { kind: "signedIn" };
            default:
              throw new Error("Unexpected sync account request");
          }
        },
      );
      let confirmed = false;
      Reflect.set(
        window,
        "__syncPairingInvoke",
        (request: { action: string }) => {
          switch (request.action) {
            case "start":
              return {
                kind: "started",
                attempt: pairingAttempt,
                request: Array<number>(32).fill(12),
              };
            case "poll":
              return confirmed
                ? { kind: "admitted" }
                : { kind: "comparing", code: "731204" };
            case "confirmMatch":
              confirmed = true;
              return { kind: "waitingForPeer" };
            default:
              throw new Error("Unexpected sync pairing request");
          }
        },
      );
      let downloads = 0;
      let catalogs = 0;
      let accessChecks = 0;
      Reflect.set(
        window,
        "__syncRestoreInvoke",
        (request: {
          action: string;
          key?: string;
          selected?: { copy: string };
        }) => {
          switch (request.action) {
            case "availability":
              return { kind: "availability", available };
            case "catalog":
              if (catalogs++ === 0 && firstCatalogError) {
                if (firstCatalogError === "syncRestore.signInAgain") {
                  hasSavedSession = false;
                  Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
                    kind: "savedAccounts",
                    emails: [alternateEmail],
                  }));
                }
                throw firstCatalogError;
              }
              if (!hasSavedSession) throw "syncRestore.signInAgain";
              return {
                kind: "catalog",
                ...owner,
                copies: [other, copy],
                workspaceNames: {
                  [copy]: "Garden log",
                  [other]:
                    pairing === "sameName" ? "Garden log" : "Archive notes",
                },
                deviceNames: {
                  [desktop]: "desk.example.test",
                  [laptop]: "garden-mac.local",
                },
                approvingDevices: {},
                next: null,
                ...(pairing
                  ? {
                      approvingDevices: { [copy]: [desktop, laptop] },
                    }
                  : {}),
              };
            case "access": {
              if (savedAccess === "existing" && request.selected?.copy === copy)
                return {
                  kind: "existing",
                  binding: "first-install",
                  folder: "/Work/Garden",
                };
              const check = accessChecks++;
              if (savedAccess === "approvalExpired" && check > 0)
                throw "syncRestore.signInAgain";
              if (
                (savedAccess === "approvalPending" ||
                  savedAccess === "approvalExpired") &&
                check === 0
              )
                return { kind: "approvalPending" };
              if (
                (savedAccess === "busy" && check === 0) ||
                (savedAccess === "approvalPending" && check === 1)
              )
                throw "syncManagement.busy";
              return {
                kind: "access",
                unlocked: !!savedAccess && request.selected?.copy === copy,
              };
            }
            case "unlock":
              if (request.key === "wrong key") throw "syncRestore.keyRejected";
              return { kind: "access", unlocked: true };
            case "openExisting":
              return { kind: "opened" };
            case "download":
              if (downloads++ === 0) throw "native.workspace.folder.exists";
              if (downloads === 2) throw "syncRestore.interrupted";
              return new Promise((resolve) => {
                Reflect.set(window, "__confirmInstalled", () =>
                  resolve({ kind: "opened" }),
                );
              });
            default:
              throw new Error("Unexpected restore action");
          }
        },
      );
    },
    {
      owner,
      copy,
      other,
      pilot,
      available,
      pairing,
      firstCatalogError,
      savedAccess,
      alternateEmail,
      pairingAttempt,
      desktop,
      laptop,
    },
  );
  await page.goto("/");
}

async function requests(page: Page, ipc = "sync_restore") {
  return page.evaluate(
    (ipc) =>
      (
        Reflect.get(window, "__ipcCalls") as {
          command: string;
          args: { request: { action: string } };
        }[]
      )
        .filter(({ command }) => command === ipc)
        .map(({ args }) => args.request),
    ipc,
  );
}

for (const [pilot, available] of [
  [false, true],
  [true, false],
] as const) {
  test(`keeps restore out of the chooser when ${pilot ? "unsupported" : "opted out"}`, async ({
    page,
  }) => {
    await start(page, pilot, available);
    await expect(button(page, /^Open a workspace/)).toBeVisible();
    if (pilot)
      await expect
        .poll(async () => (await requests(page))[0]?.action)
        .toBe("availability");
    await expect(button(page, /Bring a workspace from sync/)).toHaveCount(0);
  });
}

test("offers the registered folder without starting another download", async ({
  page,
}) => {
  await start(page, true, true, true, undefined, "existing");
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await button(page, "Select workspace Garden log").click();
  await expect(page.getByText("/Work/Garden", { exact: true })).toBeVisible();
  await button(page, "Download a new copy").click();
  await button(page, "Back").click();
  await button(page, "Open existing workspace").click();
  await expect(button(page, /^Bring a workspace from sync/)).toBeVisible();
  expect((await requests(page)).slice(3)).toEqual([
    {
      action: "openExisting",
      email,
      selected: { ...owner, copy },
      binding: "first-install",
    },
  ]);
});

test("a separate download keeps the reviewed copy through collisions and interruptions", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 760 });
  await start(page, true, true, true, undefined, "existing");
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await button(page, "Select workspace Garden log").click();
  await expect(page.getByText(/only synced changes/)).toBeVisible();
  await button(page, "Download a new copy").click();
  await button(page, "Download and open").click();
  await expect(page.getByRole("alert")).toContainText(/already exists/);
  await page.keyboard.press("Escape");
  await page.getByLabel("New folder name").fill("Second garden");
  await button(page, "Download and open").click();
  await expect(page.getByRole("alert")).toContainText(
    /Resume to check the same folder/,
  );
  await page.keyboard.press("Escape");
  await button(page, "Resume download").click();
  await expect(page.getByRole("progressbar")).toBeVisible();
  await page.evaluate(() => Reflect.get(window, "__confirmInstalled")());
  await expect(button(page, /^Bring a workspace from sync/)).toBeVisible();
  const calls = (await requests(page)).slice(3);
  expect(calls).toHaveLength(3);
  for (const call of calls)
    expect(call).toMatchObject({
      action: "download",
      selected: { ...owner, copy },
      separateFrom: "first-install",
    });
  expect(calls[2]).toEqual(calls[1]);
  expect(calls[2]).toMatchObject({ name: "Second garden" });
});

for (const savedAccess of ["confirmed", "busy"] as const) {
  test(`continues with saved workspace access after ${savedAccess === "busy" ? "retrying a blocked check" : "selecting the copy"}`, async ({
    page,
  }) => {
    await start(page, true, true, true, undefined, savedAccess);
    await button(page, /^Bring a workspace from sync/).click();
    await page.getByLabel("Email address").fill(email);
    await button(page, "Sign in").click();
    await button(page, "Select workspace Garden log").click();
    if (savedAccess === "busy") {
      await expect(page.getByRole("alert")).toContainText(
        "Another sync action is in progress.",
      );
      await expect(button(page, "Send device request")).toHaveCount(0);
      await button(page, "Dismiss").click();
      await button(page, "Retry").click();
    }
    await expect(
      page.getByRole("heading", {
        name: "Choose where to save this workspace",
      }),
    ).toBeVisible();
    await expect(button(page, "Send device request")).toHaveCount(0);
    await expect(button(page, "Use recovery key")).toHaveCount(0);
    expect(await requests(page, "sync_pairing")).toEqual([]);
    expect(
      (await requests(page)).filter(({ action }) => action === "access"),
    ).toEqual(
      Array.from({ length: savedAccess === "busy" ? 2 : 1 }, () => ({
        action: "access",
        email,
        selected: { ...owner, copy },
      })),
    );
  });
}

test("checks an earlier device approval for the same copy without sending a new request", async ({
  page,
}) => {
  await start(page, true, true, true, undefined, "approvalPending");
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await button(page, "Select workspace Garden log").click();

  const pending = page.getByRole("heading", {
    name: "Device approval isn’t confirmed yet",
  });
  await expect(pending).toBeVisible();
  await expect(page.getByText("Garden log")).toBeVisible();
  await expect(button(page, "Send device request")).toHaveCount(0);
  await expect(button(page, "Use recovery key")).toHaveCount(0);
  await expect(button(page, "Download and open")).toHaveCount(0);
  await button(page, "Check approval").click();
  await expect(page.getByRole("alert")).toContainText(
    "Another sync action is in progress.",
  );
  await button(page, "Dismiss").click();
  await expect(pending).toBeVisible();
  await expect(button(page, "Check approval")).toBeFocused();
  await button(page, "Check approval").click();
  await expect(
    page.getByRole("heading", { name: "Choose where to save this workspace" }),
  ).toBeVisible();

  expect((await requests(page)).slice(1)).toEqual([
    { action: "catalog", email },
    ...Array.from({ length: 3 }, () => ({
      action: "access",
      email,
      selected: { ...owner, copy },
    })),
  ]);
  expect(await requests(page, "sync_pairing")).toEqual([]);
  expect(
    (await requests(page, "sync_account")).map(({ action }) => action),
  ).toEqual(["savedAccounts", "session"]);
});

test("offers sign-in when the session expires while checking an earlier approval", async ({
  page,
}) => {
  await start(page, true, true, true, undefined, "approvalExpired");
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await button(page, "Select workspace Garden log").click();
  await button(page, "Check approval").click();
  await expect(page.getByRole("alert")).toContainText(
    "Your sign-in is no longer active.",
  );
  await expect(button(page, "Sign in to Situate")).toBeVisible();
  expect(await requests(page, "sync_pairing")).toEqual([]);
});

test("access denial is distinct from a network failure or expired sign-in", async ({
  page,
}) => {
  await start(page, true, true, false, "syncRestore.accessDenied");
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await expect(page.getByRole("alert")).toContainText(
    "Check that you chose the right account and workspace.",
  );
  await page.keyboard.press("Escape");
  await expect(button(page, "Retry")).toBeVisible();
  await expect(button(page, "Sign in to Situate")).toHaveCount(0);
});

test("a blocked catalog can be retried without another sign-in", async ({
  page,
}) => {
  await start(page, true, true, false, "syncManagement.busy");
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await expect(page.getByRole("alert")).toContainText(
    "Another sync action is in progress.",
  );
  await expect(button(page, /^Select workspace/)).toHaveCount(0);
  await expect(button(page, "Sign in to Situate")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await button(page, "Retry").click();
  await button(page, "Select workspace Garden log").click();
  await expect(
    page.getByRole("heading", { name: "Unlock this workspace" }),
  ).toBeVisible();
  expect(
    (await requests(page)).filter(({ action }) => action === "catalog"),
  ).toEqual([
    { action: "catalog", email },
    { action: "catalog", email },
  ]);
  expect(
    (await requests(page, "sync_account")).map(({ action }) => action),
  ).toEqual(["savedAccounts", "session"]);
});

test("an expired catalog sign-in can be recovered with a new code", async ({
  page,
}) => {
  await start(page, true, true, false, "syncRestore.signInAgain");
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();

  await expect(page.getByRole("alert")).toContainText(
    "Your sign-in is no longer active.",
  );
  await expect(button(page, /^Select workspace/)).toHaveCount(0);
  await button(page, "Sign in to Situate").click();
  await expect(button(page, alternateEmail)).toBeVisible();
  expect((await requests(page)).slice(1)).toEqual([
    { action: "catalog", email },
  ]);
  await button(page, "Add another account").click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await page.getByLabel("Email code").fill("731204");
  await button(page, "Verify code").click();

  await button(page, "Select workspace Garden log").click();
  await expect(page.getByText("Garden log")).toBeVisible();
  expect((await requests(page)).slice(1)).toEqual([
    { action: "catalog", email },
    { action: "catalog", email },
    { action: "access", email, selected: { ...owner, copy } },
  ]);
  expect(
    (await requests(page, "sync_account")).map(({ action }) => action),
  ).toEqual([
    "savedAccounts",
    "session",
    "savedAccounts",
    "session",
    "requestCode",
    "verifyCode",
  ]);
});

test("restores the selected copy only after explicit download and resumes the same folder", async ({
  page,
}) => {
  await start(page);
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await expect(
    page.getByRole("heading", { name: "Synced workspaces" }),
  ).toBeVisible();
  await expect(page.locator(".restore-catalog .sync-identity-name")).toHaveText(
    ["Archive notes", "Garden log"],
  );
  await button(page, "Select workspace Garden log").click();
  await expect(button(page, "Send device request")).toHaveCount(0);
  await page.getByText("Can’t unlock this workspace?", { exact: true }).click();
  await expect(page.getByText(/Signing in alone isn’t enough/)).toBeVisible();
  await button(page, "Use recovery key").click();
  const key = page.getByLabel("Workspace recovery key");
  await expect(key).toBeFocused();
  await key.fill("wrong key");
  await button(page, "Unlock").click();
  await expect(key).toHaveAccessibleDescription(
    /couldn’t unlock the selected workspace/,
  );
  await expect(key).toHaveValue("");
  await key.fill("saved fixture recovery key");
  await button(page, "Unlock").click();
  await page.getByLabel("New folder name").fill("Restored garden");
  await expect(page.getByText(path, { exact: true })).toBeVisible();
  expect((await requests(page)).map(({ action }) => action)).toEqual([
    "availability",
    "catalog",
    "access",
    "unlock",
    "unlock",
  ]);
  await button(page, "Download and open").click();
  await expect(page.getByRole("alert")).toContainText(/already exists/);
  await page.keyboard.press("Escape");
  await expect(button(page, "Download and open")).toBeVisible();
  await button(page, "Download and open").click();
  await expect(page.getByRole("alert")).toContainText(
    /Resume to check the same folder/,
  );
  await page.keyboard.press("Escape");
  await expect(
    page.getByRole("heading", { name: "Download paused" }),
  ).toBeVisible();
  await expect(page.getByText(path, { exact: true })).toBeVisible();
  await expect(button(page, "Resume download")).toBeFocused();
  await button(page, "Resume download").click();
  await expect(
    page.getByRole("progressbar", { name: "Downloading workspace" }),
  ).toBeVisible();
  await expect(button(page, /^Open a workspace/)).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, "__confirmInstalled")());
  await expect(
    page.getByRole("heading", { name: "Bring a workspace from sync" }),
  ).not.toBeVisible();
  expect(
    (await requests(page)).filter(({ action }) => action === "download"),
  ).toEqual(
    Array.from({ length: 3 }, () => ({
      action: "download",
      email,
      selected: { ...owner, copy },
      parent: parent.id,
      name: "Restored garden",
      destination: path,
    })),
  );
});

test("Cancel request works during a pending device check without sending overlapping actions", async ({
  page,
}) => {
  await start(page, true, true, true);
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  await button(page, "Select workspace Garden log").click();
  await page
    .getByRole("combobox", { name: "Which device already has this workspace?" })
    .click();
  await page.getByRole("option", { name: "garden-mac.local" }).click();
  await page.evaluate(() => {
    const pairing = Reflect.get(window, "__syncPairingInvoke");
    Reflect.set(
      window,
      "__syncPairingInvoke",
      (request: { action: string }) => {
        if (request.action === "decline") return { kind: "declined" };
        if (request.action !== "poll") return pairing(request);
        return new Promise((resolve) => {
          Reflect.set(window, "__finishCheck", () =>
            resolve({ kind: "waitingForCode" }),
          );
        });
      },
    );
  });
  await button(page, "Send device request").click();
  const cancel = button(page, "Cancel request");
  await cancel.focus();
  await page.waitForFunction(() => Reflect.has(window, "__finishCheck"));
  const waiting = page
    .getByRole("status")
    .filter({ hasText: "Waiting for approval." });
  await expect(waiting.locator("svg")).toHaveAttribute("aria-hidden", "true");
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await expect(waiting.locator("svg .rest")).not.toHaveCSS(
    "animation-name",
    "none",
  );
  expect(await cancel.isEnabled()).toBe(true);
  await expect(cancel).toBeFocused();
  await cancel.click();
  await expect(cancel).toBeDisabled();
  expect((await requests(page, "sync_pairing")).slice(1)).toEqual([
    { action: "poll", attempt: pairingAttempt },
  ]);
  await page.evaluate(() => Reflect.get(window, "__finishCheck")());
  await expect(waiting).toHaveCount(0);
  await expect(button(page, "Send device request")).toBeEnabled();
  expect((await requests(page, "sync_pairing")).slice(1)).toEqual([
    { action: "poll", attempt: pairingAttempt },
    { action: "decline", attempt: pairingAttempt },
  ]);
});

test("pairs only the selected copy and device even when copies share a name", async ({
  page,
}) => {
  await start(page, true, true, "sameName");
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Sign in").click();
  const matches = button(page, "Select workspace Garden log");
  await expect(matches).toHaveCount(2);
  await matches.first().click();
  await expect(button(page, "Send device request")).toHaveCount(0);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await matches.last().click();
  await expect(button(page, "Send device request")).toBeDisabled();
  await page
    .getByRole("combobox", { name: "Which device already has this workspace?" })
    .click();
  await expect(
    page.getByRole("option", { name: "desk.example.test" }),
  ).toBeVisible();
  await page.getByRole("option", { name: "garden-mac.local" }).click();
  await expect(
    page.getByRole("combobox", {
      name: "Which device already has this workspace?",
    }),
  ).toContainText("garden-mac.local");
  await expect(page.getByText(/c1c6bda8|c1c6 bda8/)).toHaveCount(0);
  expect(await requests(page, "sync_pairing")).toEqual([]);
  await button(page, "Send device request").click();
  await expect(
    page.getByText("On garden-mac.local, open Synchronization", {
      exact: false,
    }),
  ).toBeVisible();
  await expect(page.getByText("731204", { exact: true })).toBeVisible();
  await expect(page.locator(".pairing-chooser .situate-loading")).toHaveCount(
    0,
  );
  expect(await requests(page, "sync_pairing")).toEqual([
    { action: "start", email, selected: { ...owner, copy }, approver: laptop },
    { action: "poll", attempt: pairingAttempt },
  ]);
  await expect(button(page, "Download and open")).toHaveCount(0);
  await button(page, "Codes match").click();
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "Waiting for confirmation on garden-mac.local." }),
  ).toBeVisible();
  await expect(page.getByText("731204", { exact: true })).toHaveCount(0);
  await expect(button(page, "Download and open")).toBeEnabled();
  expect((await requests(page, "sync_pairing")).slice(2)).toEqual([
    { action: "confirmMatch", attempt: pairingAttempt },
    { action: "poll", attempt: pairingAttempt },
  ]);
  expect((await requests(page)).map(({ action }) => action)).toEqual([
    "availability",
    "catalog",
    "access",
    "access",
  ]);
});
