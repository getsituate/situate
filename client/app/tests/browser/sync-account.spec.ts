import type { Page } from "@playwright/test";

import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const email = "tester@signup.example.test";
const challengeId = "a".repeat(32);
const uuidV4 =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const menu = (page: Page) =>
  page.getByRole("button", { name: "Application actions" });
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const dialog = (page: Page, name: string) =>
  page.getByRole("dialog", { name, exact: true });

type Answer = { reply: object } | { error: object } | { defer: object };
const deletionAccount = "00112233-4455-4677-8899-aabbccddeeff";
const deletionDevice = "12345678-9abc-4def-8012-3456789abcde";
const deletionCopy = "12223242-4252-4272-8292-a2b2c2d2e2f2";
const deletionFlow = "c1c2c3c4-c5c6-4c7c-8c8c-c9c0c1c2c3c4";
async function start(
  page: Page,
  available: boolean,
  answers: Record<string, Answer[]> = {},
  failSave = false,
  mobile = false,
) {
  let enabled = false;
  await page.exposeFunction(
    "__syncPilotPreference",
    (value: boolean | undefined) => {
      if (!available) return null;
      if (typeof value === "boolean") {
        if (failSave) throw new Error("Cannot write device preference");
        enabled = value;
      }
      return enabled;
    },
  );
  await workspaceFixture(page, {
    ready: true,
    mobile,
    firstDayCreation: mobile,
    known: [],
    open: [],
    current: null,
    failures: [],
    error: null,
  });
  await page.addInitScript((answers) => {
    const saved = new Set<string>();
    Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
      kind: "savedAccounts",
      emails: [...saved],
    }));
    Reflect.set(
      window,
      "__syncAccountInvoke",
      (request: { action: string; email: string }) => {
        const answer =
          request.action === "session" && !answers.session
            ? { reply: { kind: "session", hasSavedSession: false } }
            : answers[request.action]?.shift();
        if (!answer)
          throw new Error(`Unexpected sync action: ${request.action}`);
        if ("error" in answer) {
          if (Reflect.get(answer.error, "reason") === "sessionExpired")
            saved.delete(request.email);
          throw answer.error;
        }
        if ("defer" in answer) {
          return new Promise((resolve) => {
            Reflect.set(window, "__finishSyncRequest", () =>
              resolve(answer.defer),
            );
          });
        }
        if (
          Reflect.get(answer.reply, "kind") === "signedIn" ||
          Reflect.get(answer.reply, "hasSavedSession")
        )
          saved.add(request.email);
        if (Reflect.get(answer.reply, "kind") === "signedOutAll")
          saved.delete(request.email);
        return answer.reply;
      },
    );
  }, answers);
  await page.goto("/");
}

async function requests(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { request: { action: string; attemptId?: string } };
      }[]
    )
      .filter(
        ({ command, args }) =>
          command === "sync_account" && args.request.action !== "savedAccounts",
      )
      .map(({ args }) => args.request),
  );
}

async function openDeletion(
  page: Page,
  outcome: "deleted" | "sessionExpired" | "throttled" = "deleted",
) {
  await page.addInitScript(
    ({ account, device, copy, flow, outcome }) => {
      Reflect.set(
        window,
        "__syncAccountDeletionInvoke",
        (request: { action: string }) => {
          switch (request.action) {
            case "review":
              return {
                kind: "review",
                account,
                device,
                copies: [copy],
                flow,
                workspaceNames: { [copy]: "Garden log" },
              };
            case "sendCode":
              if (outcome === "throttled")
                throw { reason: "throttled", retryAfterSeconds: 30 };
              return { kind: "codeSent" };
            case "verifyCode":
              return { kind: "verified" };
            case "confirm":
              if (outcome === "sessionExpired")
                throw { reason: "sessionExpired" };
              Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
                kind: "savedAccounts",
                emails: [],
              }));
              return { kind: "deleted", credentialCleanupPending: false };
            case "cancel":
              return { kind: "cancelled" };
            default:
              throw new Error("Unexpected deletion action");
          }
        },
      );
      Reflect.set(
        window,
        "__syncRestoreInvoke",
        (request: { action: string }) => {
          if (request.action === "availability")
            return { kind: "availability", available: true };
          if (request.action === "catalog")
            return {
              kind: "catalog",
              account,
              device,
              copies: [copy],
              workspaceNames: { [copy]: "Garden log" },
            };
          throw new Error("Unexpected restore action");
        },
      );
    },
    {
      account: deletionAccount,
      device: deletionDevice,
      copy: deletionCopy,
      flow: deletionFlow,
      outcome,
    },
  );
  await start(page, true, {
    session: [{ reply: { kind: "session", hasSavedSession: true } }],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await chooseAction(page, "Delete account");
}

async function deletionRequests(page: Page, command = "sync_account_deletion") {
  return page.evaluate(
    (command) =>
      (
        Reflect.get(window, "__ipcCalls") as {
          command: string;
          args: { request: { action: string } };
        }[]
      )
        .filter((call) => call.command === command)
        .map(({ args }) => args.request),
    command,
  );
}

test("a code wait keeps account deletion at review without sending another request", async ({
  page,
}) => {
  await page.clock.install();
  await openDeletion(page, "throttled");
  await button(page, "Continue to verification").click();
  await expect(page.getByRole("timer")).toContainText(
    "Request another code in 30 sec.",
  );
  await page.clock.fastForward(30_000);
  await expect(page.getByRole("alert")).toHaveText(
    "You can request another code now.",
  );
  await button(page, "Dismiss").click();
  await expect(dialog(page, "Delete Situate account?")).toBeVisible();
  expect((await deletionRequests(page)).map((r) => r.action)).toEqual([
    "review",
    "sendCode",
  ]);
});

for (const outcome of ["deleted", "sessionExpired"] as const) {
  test(`confirms account deletion separately and handles ${outcome} without retrying`, async ({
    page,
  }) => {
    await openDeletion(page, outcome);
    const review = dialog(page, "Delete Situate account?");
    await expect(review).toContainText(email);
    await expect(
      review.getByRole("list", { name: "Workspaces that will stop syncing" }),
    ).toContainText("Garden log");
    await expect(review).not.toContainText(deletionCopy);
    await expect(review).toContainText(
      "Local workspace folders and changes stay",
    );
    expect(await deletionRequests(page)).toEqual([{ action: "review", email }]);
    await button(page, "Continue to verification").click();
    const verification = dialog(page, "Verify account deletion");
    await expect(verification).toContainText(email);
    await verification.getByLabel("Email code").fill("012345");
    await button(page, "Verify code").click();
    await expect(review).toBeVisible();
    await expect(button(page, "Delete account")).toBeEnabled();
    expect(await deletionRequests(page)).toEqual([
      { action: "review", email },
      { action: "sendCode", flow: deletionFlow },
      { action: "verifyCode", flow: deletionFlow, code: "012345" },
    ]);
    await button(page, "Delete account").click();
    if (outcome === "sessionExpired") {
      await expect(page.getByRole("alert")).toContainText(
        `couldn’t confirm whether ${email} was deleted`,
      );
      await expect(button(page, "Delete account")).not.toBeVisible();
      await page.keyboard.press("Escape");
      await expect(
        page.getByRole("status").filter({ hasText: "was deleted" }),
      ).toHaveCount(0);
      await expect(actions(page)).toBeFocused();
    } else {
      await expect(
        page.getByText(`${email} was deleted.`, { exact: false }),
      ).toBeVisible();
      await expect(button(page, "Sign in")).toBeFocused();
    }
    expect(
      (await deletionRequests(page)).filter(
        ({ action }) => action === "confirm",
      ),
    ).toEqual([{ action: "confirm", flow: deletionFlow }]);
    expect(
      (await deletionRequests(page, "sync_restore")).map(
        ({ action }) => action,
      ),
    ).toEqual(["availability"]);
  });
}

test("lets the user review and download a copy without sending a deletion code", async ({
  page,
}) => {
  await openDeletion(page);
  await button(page, "Download a copy first").click();
  await expect(
    page.getByRole("heading", { name: "Synced workspaces" }),
  ).toBeVisible();
  expect(await deletionRequests(page)).toEqual([
    { action: "review", email },
    { action: "cancel", flow: deletionFlow },
  ]);
  expect(await deletionRequests(page, "sync_restore")).toContainEqual({
    action: "catalog",
    email,
    account: deletionAccount,
    device: deletionDevice,
  });
});

async function experimental(page: Page) {
  await menu(page).click();
  await page.getByRole("menuitem", { name: "Experimental Features" }).click();
  return dialog(page, "Experimental Features");
}

const actions = (page: Page, address = email) =>
  button(page, `Account actions for ${address}`);
async function chooseAction(page: Page, name: string, address = email) {
  await actions(page, address).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
}
async function signIn(page: Page) {
  await menu(page).click();
  await page.getByRole("menuitem", { name: "Situate account" }).click();
  await button(page, "Sign in").click();
  await page.getByLabel("Email address").fill(email);
}

async function enable(page: Page) {
  await experimental(page);
  await button(page, "Enable on this device").click();
  await expect(
    page.getByText("You can now sign in from the workspace chooser menu."),
  ).toBeVisible();
  await button(page, "Close").click();
}

test("offers iOS sign-in only after opt-in and keeps desktop actions hidden", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await start(page, true, {}, false, true);
  await enable(page);
  await menu(page).click();
  await expect(
    page.getByRole("menuitem", { name: "Quit Situate" }),
  ).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Situate account" }).click();
  await expect(button(page, "Sign in")).toBeVisible();
  expect(await requests(page)).toEqual([]);
});

test(
  "discloses pilot risks before enabling on a supported build",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await start(page, true);
    await menu(page).click();
    await expect(
      page.getByRole("menuitem", { name: "Situate account" }),
    ).toHaveCount(0);
    await page.getByRole("menuitem", { name: "Experimental Features" }).click();
    const features = dialog(page, "Experimental Features");
    await expect(
      features.getByText("During the pilot, synced copies may be deleted.", {
        exact: false,
      }),
    ).toBeVisible();
    await expect(button(page, "Enable on this device")).toBeEnabled();
    await visual.capture("workspaces.sync-pilot-off");
    await button(page, "Enable on this device").focus();
    await page.keyboard.press("Space");
    await expect(features.getByRole("status")).toContainText(
      "You can now sign in from the workspace chooser menu.",
    );
    const disable = button(page, "Disable on this device");
    await expect(disable).toBeEnabled();
    await disable.focus();
    await visual.capture("workspaces.sync-pilot-enabled");
    await page.keyboard.press("Escape");
    await expect(features).not.toBeVisible();
    await expect(menu(page)).toBeFocused();
    await menu(page).click();
    await expect(
      page.getByRole("menuitem", { name: "Situate account" }),
    ).toBeVisible();
    expect(await requests(page)).toEqual([]);
  },
);

test("account settings return to the signed-in addresses without starting sync @visual-desktop", async ({
  page,
  visual,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await workspaceFixture(page, shellState);
  await page.addInitScript(() => {
    const saved = new Set<string>();
    Reflect.set(window, "__syncPilotPreference", () => true);
    Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
      kind: "savedAccounts",
      emails: [...saved],
    }));
    Reflect.set(
      window,
      "__syncAccountInvoke",
      (request: { action: string; email: string }) => {
        switch (request.action) {
          case "session":
            return {
              kind: "session",
              hasSavedSession: saved.has(request.email),
            };
          case "requestCode":
            return { kind: "codeSent", challengeId: "a".repeat(32) };
          case "verifyCode":
            saved.add(request.email);
            return { kind: "signedIn" };
          case "listSessions":
            return {
              kind: "sessions",
              sessions: [
                { sessionId: "current", current: true, hostname: "Studio" },
                {
                  sessionId: "remote",
                  current: false,
                  hostname: "Garden laptop",
                },
              ],
            };
          case "signOut":
            saved.delete(request.email);
            return { kind: "signedOut" };
          case "signOutAll":
            saved.delete(request.email);
            return { kind: "signedOutAll" };
          default:
            throw new Error("Unexpected account request");
        }
      },
    );
    Reflect.set(
      window,
      "__syncAccountDeletionInvoke",
      ({ action }: { action: string }) => {
        if (action === "review")
          return { kind: "review", flow: "review", copies: [] };
        if (action === "cancel") return { kind: "cancelled" };
        throw new Error("Unexpected deletion request");
      },
    );
  });
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Situate account").click();
  const list = page.getByRole("region", { name: "Situate account" });
  await expect(button(page, "Sign in")).toBeVisible();
  await visual.capture("account.signed-out");
  const other = "work@example.test";
  for (const address of [email, other]) {
    await button(
      page,
      address === email ? "Sign in" : "Add another account",
    ).click();
    await page.getByLabel("Email address").fill(address);
    await button(page, "Send code").click();
    const code = page.getByLabel("Email code");
    await expect(code).toBeFocused();
    await code.fill("123456");
    await button(page, "Verify code").click();
    await expect(actions(page, address)).toBeFocused();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    if (address === email) await visual.capture("account.signed-in");
  }
  await expect(list.getByRole("listitem")).toHaveText([email, other]);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menuitem")).toHaveText([
    "Signed-in devices",
    "Sign in with a new code",
    "Sign out on this device",
    "Sign out on all devices",
    "Delete account",
  ]);
  await expect(page.getByRole("menuitem").first()).toBeFocused();
  await visual.capture("account.actions");
  await page.keyboard.press("Escape");
  await expect(actions(page, other)).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(
    page.getByRole("menuitem", { name: "Delete account" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog(page, "Delete Situate account?")).toContainText(other);
  await button(page, "Cancel").click();
  await expect(actions(page, other)).toBeFocused();
  expect(await deletionRequests(page)).toEqual([
    { action: "review", email: other },
    { action: "cancel", flow: "review" },
  ]);
  expect(
    await page.evaluate(() =>
      Reflect.get(window, "__ipcCalls")
        .filter(
          (call: { command: string }) =>
            call.command === "sync_account_deletion",
        )
        .map((call: { args: { scope: string } }) => call.args.scope),
    ),
  ).toEqual([shellState.current!.id, shellState.current!.id]);
  await chooseAction(page, "Sign in with a new code", other);
  await button(page, "Can’t access your email?").click();
  await expect(dialog(page, "Recover account access")).toContainText(
    "Don’t share sign-in codes or recovery keys.",
  );
  await page.keyboard.press("Escape");
  expect(await requests(page)).toHaveLength(6);
  await button(page, "Send code").click();
  await page.getByLabel("Email code").fill("654321");
  await button(page, "Verify code").click();
  await expect(actions(page, other)).toBeFocused();
  expect((await requests(page)).slice(6)).toMatchObject([
    { action: "requestCode", email: other },
    { action: "verifyCode", email: other },
  ]);
  await chooseAction(page, "Sign out on all devices", other);
  await button(page, "Cancel").click();
  await expect(actions(page, other)).toBeFocused();
  await chooseAction(page, "Signed-in devices", other);
  const devices = dialog(page, "Signed-in devices");
  await expect(devices).toContainText(other);
  await expect(devices).toContainText("Garden laptop");
  await visual.capture("account.devices");
  await button(page, "Sign out").click();
  await expect(dialog(page, "Sign out on the selected device?")).toContainText(
    "Garden laptop",
  );
  await visual.capture("account.sign-out-device");
  await page.keyboard.press("Escape");
  await expect(button(page, "Sign out")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(actions(page, other)).toBeFocused();
  await chooseAction(page, "Sign out on this device", email);
  await expect(button(page, "Add another account")).toBeFocused();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(list.getByRole("listitem")).toHaveText([other]);
  await chooseAction(page, "Sign out on all devices", other);
  await button(page, "Sign out on all devices").click();
  await expect(button(page, "Sign in")).toBeFocused();
  expect((await requests(page)).slice(8)).toEqual([
    { action: "listSessions", email: other },
    { action: "signOut", email },
    { action: "signOutAll", email: other },
  ]);
  expect(
    (await deletionRequests(page, "workspace_sync_setup")).filter(
      ({ action }) => action !== "status",
    ),
  ).toEqual([]);
});

test("German sign-in shows the code wait on a narrow screen", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 720 });
  await page.clock.install();
  await workspaceFixture(page, shellState, {
    localization: {
      language: "de",
      formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
      writable: true,
    },
  });
  await page.addInitScript(() => {
    Reflect.set(window, "__syncPilotPreference", () => true);
    Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
      kind: "savedAccounts",
      emails: [],
    }));
    Reflect.set(
      window,
      "__syncAccountInvoke",
      ({ action }: { action: string }) => {
        if (action === "session")
          return { kind: "session", hasSavedSession: false };
        throw { reason: "throttled", retryAfterSeconds: 125 };
      },
    );
  });
  await page.goto("/");
  await button(page, "Navigation öffnen").click();
  await button(page, "Einstellungen").click();
  await button(page, "Situate-Konto").click();
  await button(page, "Anmelden").click();
  await page.getByLabel("E-Mail-Adresse").fill(email);
  await button(page, "Code senden").click();
  await expect(page.getByRole("timer")).toHaveText(
    "Du kannst in 2 Min. 5 Sek. einen neuen Code anfordern.",
  );
  await expect(page.getByRole("timer")).toBeInViewport();
});

test("German account actions stay reachable beside a long address in a narrow pane", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 390, height: 720 });
  await workspaceFixture(page, shellState, {
    localization: {
      language: "de",
      formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
      writable: true,
    },
  });
  const address =
    "a.long.address.for.personal.projects.and.reading.notes@example.test";
  await page.addInitScript((address) => {
    Reflect.set(window, "__syncPilotPreference", () => true);
    Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
      kind: "savedAccounts",
      emails: [address],
    }));
    Reflect.set(window, "__syncAccountInvoke", () => ({
      kind: "sessions",
      sessions: [
        { sessionId: "here", current: true, hostname: null },
        { sessionId: "away", current: false, hostname: "a".repeat(90) },
      ],
    }));
  }, address);
  await page.goto("/");
  await button(page, "Navigation öffnen").click();
  await button(page, "Einstellungen").click();
  await button(page, "Situate-Konto").click();
  const trigger = button(page, `Kontoaktionen für ${address}`);
  await expect(trigger).toBeInViewport();
  await expect(page.getByText(address, { exact: true })).toBeInViewport();
  expect(
    await page
      .locator(".settings-content")
      .evaluate((node) => node.scrollWidth <= node.clientWidth),
  ).toBe(true);
  await trigger.press("ArrowDown");
  await expect(
    page.getByRole("menuitem", { name: "Angemeldete Geräte" }),
  ).toBeFocused();
  await expect(
    page.getByRole("menuitem", { name: "Auf diesem Gerät abmelden" }),
  ).toBeInViewport();
  await expect(
    page.getByRole("menuitem", { name: "Konto löschen" }),
  ).toBeInViewport();
  await page.screenshot({ path: info.outputPath("account-german.png") });
  await page.keyboard.press("Enter");
  await expect(dialog(page, "Angemeldete Geräte")).toContainText(
    "Dieses Gerät",
  );
  await expect(button(page, "Abmelden")).toBeInViewport();
  await button(page, "Abmelden").click();
  const confirm = dialog(page, "Auf dem ausgewählten Gerät abmelden?");
  await expect(confirm).toContainText(address);
  await expect(confirm).toContainText("a".repeat(90));
  await expect(button(page, "Abmelden")).toBeInViewport();
  expect(
    await confirm.evaluate((node) => node.scrollWidth <= node.clientWidth),
  ).toBe(true);
});

test("opening Situate account in an existing workspace needs no configured service", async ({
  page,
}) => {
  await workspaceFixture(page, shellState);
  await page.addInitScript(() => {
    Reflect.set(window, "__syncPilotPreference", () => true);
    Reflect.set(window, "__syncSavedAccountsInvoke", () => {
      throw { reason: "notConfigured" };
    });
  });
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Situate account").click();
  await expect(button(page, "Sign in")).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await button(page, "Sign in").click();
  const signIn = dialog(page, "Sign in to Situate");
  await expect(
    signIn.getByRole("textbox", { name: "Email address" }),
  ).toBeVisible();
  await signIn.getByRole("button", { name: "Close" }).click();
  await expect(button(page, "Sign in")).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(await requests(page)).toEqual([]);
});

test("an unreadable sign-in list is not mistaken for a signed-out device", async ({
  page,
}) => {
  await workspaceFixture(page, shellState);
  await page.addInitScript(() => {
    Reflect.set(window, "__syncPilotPreference", () => true);
    let failed = false;
    Reflect.set(window, "__syncSavedAccountsInvoke", () => {
      if (failed) return { kind: "savedAccounts", emails: [] };
      failed = true;
      throw { reason: "storage" };
    });
  });
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Situate account").click();
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t check your saved sign-ins.",
  );
  await button(page, "Dismiss").click();
  await expect(button(page, "Sign in")).toHaveCount(0);
  await button(page, "Check again").click();
  await expect(button(page, "Sign in")).toBeVisible();
  expect(await requests(page)).toEqual([]);
});

test("enables the pilot without a configured service and explains why sign-in cannot start", async ({
  page,
}) => {
  await start(page, true, {
    session: [{ error: { reason: "notConfigured" } }],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await expect(page.getByRole("alert")).toHaveText(
    "Synchronization is unavailable on this device.",
  );
  await page.keyboard.press("Escape");
  await dialog(page, "Sign in to Situate")
    .getByRole("button", { name: "Close" })
    .click();
  await expect(dialog(page, "Sign in to Situate")).not.toBeVisible();
  expect(await requests(page)).toEqual([{ action: "session", email }]);
});

test("hides the pilot without native capability and leaves local actions available", async ({
  page,
}) => {
  await start(page, false);
  await menu(page).click();
  await expect(
    page.getByRole("menuitem", { name: "Quit Situate" }),
  ).toBeVisible();
  await expect(
    page.getByRole("menuitem", { name: "Experimental Features" }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("menuitem", { name: "Situate account" }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(
    page.getByRole("button", { name: /^Open a workspace/ }),
  ).toBeEnabled();
  await expect(
    page.getByRole("button", { name: /^Create a workspace/ }),
  ).toBeEnabled();
  expect(await requests(page)).toEqual([]);
});

test("reopens the device opt-in on a different development origin", async ({
  page,
  baseURL,
}) => {
  await start(page, true);
  await enable(page);

  const firstOrigin = new URL(baseURL!);
  const nextOrigin = new URL(firstOrigin);
  nextOrigin.port = firstOrigin.port === "1420" ? "1421" : "1420";
  await page.route(`${nextOrigin.origin}/**`, async (route) => {
    const url = new URL(route.request().url());
    const response = await route.fetch({
      url: new URL(url.pathname + url.search, firstOrigin).href,
    });
    await route.fulfill({ response });
  });

  await page.goto(nextOrigin.origin);
  expect(new URL(page.url()).origin).toBe(nextOrigin.origin);
  await experimental(page);
  await expect(button(page, "Disable on this device")).toBeEnabled();
  await button(page, "Disable on this device").click();
  await expect(button(page, "Enable on this device")).toBeEnabled();

  await page.goto(firstOrigin.origin);
  await experimental(page);
  await expect(button(page, "Enable on this device")).toBeEnabled();
  expect(await requests(page)).toEqual([]);
});

test("keeps opt-in off when the device preference cannot be written", async ({
  page,
}) => {
  await start(page, true, {}, true);
  await experimental(page);
  await button(page, "Enable on this device").click();
  await expect(page.getByRole("alert")).toContainText(
    "Could not confirm your choice was saved",
  );
  await page.keyboard.press("Escape");
  await expect(button(page, "Enable on this device")).toBeEnabled();
  await button(page, "Close").click();
  await menu(page).click();
  await expect(
    page.getByRole("menuitem", { name: "Situate account" }),
  ).toHaveCount(0);
});

test("a sign-in code wait counts down without resending or losing the address", async ({
  page,
}) => {
  await page.clock.install();
  await start(page, true, {
    requestCode: [
      { error: { reason: "throttled", retryAfterSeconds: 65 } },
      { reply: { kind: "codeSent", challengeId } },
    ],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  const timer = page.getByRole("timer");
  await expect(timer).toContainText("Request another code in 1 min 5 sec.");
  await page.clock.fastForward(60_000);
  await expect(timer).toContainText("Request another code in 5 sec.");
  await page.clock.fastForward(5_000);
  await expect(page.getByRole("alert")).toHaveText(
    "You can request another code now.",
  );
  expect((await requests(page)).map((r) => r.action)).toEqual([
    "session",
    "requestCode",
  ]);
  await button(page, "Dismiss").click();
  await expect(page.getByLabel("Email address")).toHaveValue(email);
  await button(page, "Send code").click();
  await expect(page.getByLabel("Email code")).toBeFocused();
});

test("dismissing a code wait clears the timer before a new sign-in attempt", async ({
  page,
}) => {
  await start(page, true, {
    requestCode: [
      { error: { reason: "throttled", retryAfterSeconds: 3600 } },
      { error: { reason: "throttled" } },
    ],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await expect(page.getByRole("timer")).toBeVisible();
  await page.keyboard.press("Escape");
  await button(page, "Send code").click();
  await expect(page.getByRole("timer")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveText(
    "Wait a little before requesting another code.",
  );
});

test("submits an email address without checking its format in the dialog", async ({
  page,
}) => {
  const submitted = '"Person..two"@signup.example.test';
  await start(page, true, {
    requestCode: [{ error: { reason: "unavailable" } }],
  });
  await enable(page);
  await signIn(page);
  const field = page.getByLabel("Email address");
  await field.fill(submitted);
  await button(page, "Send code").click();
  await expect(page.getByRole("alert")).toContainText(
    "Could not confirm that the sign-in code was sent.",
  );
  expect((await requests(page))[1]).toMatchObject({
    action: "requestCode",
    email: submitted,
  });
  await page.keyboard.press("Escape");
  await expect(field).toHaveValue(submitted);
  await expect(field).not.toHaveAttribute("aria-invalid", "true");
});

test("reuses a saved sign-in without sending email and can request a new code explicitly", async ({
  page,
}) => {
  await start(page, true, {
    session: [{ reply: { kind: "session", hasSavedSession: true } }],
    requestCode: [{ reply: { kind: "codeSent", challengeId } }],
  });
  await enable(page);
  await signIn(page);
  await expect(page.getByRole("dialog")).toHaveCount(1);
  await button(page, "Send code").click();
  await expect(actions(page)).toBeFocused();
  expect(await requests(page)).toEqual([{ action: "session", email }]);
  await chooseAction(page, "Sign in with a new code");
  await expect(dialog(page, "Sign in with a new code")).toContainText(email);
  await expect(page.getByLabel("Email address")).toHaveCount(0);
  expect(await requests(page)).toEqual([{ action: "session", email }]);
  await button(page, "Send code").click();
  await expect(dialog(page, "Check your email")).toBeVisible();
  expect((await requests(page)).map(({ action }) => action)).toEqual([
    "session",
    "requestCode",
  ]);
});

test("verifies a code before asking to create an account; Back cancels the challenge", async ({
  page,
}) => {
  await start(page, true, {
    requestCode: [
      { reply: { kind: "codeSent", challengeId } },
      { reply: { kind: "codeSent", challengeId } },
    ],
    verifyCode: [
      { error: { reason: "rejected" } },
      { reply: { kind: "creationRequired" } },
      { reply: { kind: "creationRequired" } },
    ],
    cancel: [{ reply: { kind: "cancelled" } }],
    confirmCreation: [{ reply: { kind: "signedIn" } }],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await expect(dialog(page, "Check your email")).toBeVisible();
  const field = page.getByLabel("Email code");
  await field.fill("001234");
  await button(page, "Verify code").click();
  await expect(field).toHaveAttribute("aria-invalid", "true");
  await expect(field).toHaveAccessibleDescription(/code wasn’t accepted/);
  await expect(field).toBeFocused();
  await expect(field).toHaveValue("001234");
  await expect(page.getByRole("dialog")).toHaveCount(1);
  await field.fill("001235");
  await expect(field).not.toHaveAttribute("aria-invalid", "true");
  await button(page, "Verify code").click();
  await expect(dialog(page, "Create a Situate account")).toContainText(
    `There’s no Situate account for ${email}. Would you like to create one?`,
  );
  expect(
    (await requests(page)).some(({ action }) => action === "confirmCreation"),
  ).toBe(false);
  await button(page, "Back").click();
  await expect(dialog(page, "Sign in to Situate")).toBeVisible();
  await button(page, "Send code").click();
  await page.getByLabel("Email code").fill("003456");
  await button(page, "Verify code").click();
  await button(page, "Create account").click();
  await expect(actions(page)).toBeFocused();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("listitem")).toHaveText([email]);
  await button(page, "Close").click();
  await expect(menu(page)).toBeFocused();
  const calls = await requests(page);
  const attemptId = calls[1]?.attemptId;
  expect(attemptId).toMatch(uuidV4);
  expect(calls).toEqual([
    { action: "session", email },
    { action: "requestCode", email, attemptId },
    { action: "verifyCode", email, challengeId, code: "001234" },
    { action: "verifyCode", email, challengeId, code: "001235" },
    { action: "cancel", attemptId },
    { action: "session", email },
    { action: "requestCode", email, attemptId },
    { action: "verifyCode", email, challengeId, code: "003456" },
    { action: "confirmCreation", email, challengeId },
  ]);
});

test("cancels a pending code request without advancing after a late response", async ({
  page,
}) => {
  await start(page, true, {
    requestCode: [
      { defer: { kind: "codeSent", challengeId } },
      { reply: { kind: "codeSent", challengeId } },
    ],
    cancel: [{ reply: { kind: "cancelled" } }],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await expect(button(page, "Send code")).toBeDisabled();
  await page.waitForFunction(
    () => typeof Reflect.get(window, "__finishSyncRequest") === "function",
  );
  await page.keyboard.press("Escape");
  await expect(dialog(page, "Sign in to Situate")).not.toBeVisible();
  await page.evaluate(() => Reflect.get(window, "__finishSyncRequest")());
  await button(page, "Sign in").click();
  await page.getByLabel("Email address").fill(email);
  await expect(dialog(page, "Sign in to Situate")).toBeVisible();
  await button(page, "Send code").click();
  await expect(dialog(page, "Check your email")).toBeVisible();
  const calls = await requests(page);
  const first = calls[1]?.attemptId;
  const next = calls[4]?.attemptId;
  expect(first).toMatch(uuidV4);
  expect(next).toMatch(uuidV4);
  expect(next).not.toBe(first);
  expect(calls).toEqual([
    { action: "session", email },
    { action: "requestCode", email, attemptId: first },
    { action: "cancel", attemptId: first },
    { action: "session", email },
    { action: "requestCode", email, attemptId: next },
  ]);
});

test("an expired code returns to the email step; an existing account signs in without a creation prompt", async ({
  page,
}) => {
  await start(page, true, {
    requestCode: [
      { reply: { kind: "codeSent", challengeId } },
      { reply: { kind: "codeSent", challengeId } },
    ],
    verifyCode: [
      { error: { reason: "expired" } },
      { reply: { kind: "signedIn" } },
    ],
  });
  await enable(page);
  await signIn(page);
  for (const code of ["123456", "234567"]) {
    await button(page, "Send code").click();
    await page.getByLabel("Email code").fill(code);
    await button(page, "Verify code").click();
    if (code === "123456") {
      await expect(page.getByRole("alert")).toContainText(
        "Request a new code.",
      );
      await page.keyboard.press("Escape");
      await expect(page.getByLabel("Email address")).toHaveValue(email);
    }
  }
  await expect(actions(page)).toBeFocused();
  await expect(button(page, "Create account")).toHaveCount(0);
});

test("requires a fresh code when account creation cannot be confirmed", async ({
  page,
}) => {
  await start(page, true, {
    requestCode: [{ reply: { kind: "codeSent", challengeId } }],
    verifyCode: [{ reply: { kind: "creationRequired" } }],
    confirmCreation: [{ error: { reason: "timeout" } }],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await page.getByLabel("Email code").fill("123456");
  await button(page, "Verify code").click();
  await button(page, "Create account").click();
  await expect(page.getByRole("alert")).toContainText(
    "could not confirm account creation. Request a new code",
  );
  await page.keyboard.press("Escape");
  await expect(button(page, "Send code")).toBeEnabled();
  await expect(button(page, "Create account")).toHaveCount(0);
});

const caller = { sessionId: "caller-id", current: true, hostname: null };
const remote = { sessionId: "remote-id", current: false, hostname: "Laptop" };
const twin = { ...remote, sessionId: "twin-id" };
const replacement = { ...remote, sessionId: "replacement-id" };
const listSessions = { action: "listSessions", email };
const endSession = {
  action: "signOutSession",
  email,
  callerSessionId: "caller-id",
  sessionId: "twin-id",
};
const listed = (...sessions: (typeof remote)[]): Answer => ({
  reply: { kind: "sessions", sessions: [caller, ...sessions] },
});
async function reviewSession(page: Page, answer: Answer, ...updates: Answer[]) {
  await start(page, true, {
    session: [{ reply: { kind: "session", hasSavedSession: true } }],
    listSessions: [listed(remote, twin), ...updates],
    signOutSession: [answer],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await chooseAction(page, "Signed-in devices");
  const devices = dialog(page, "Signed-in devices");
  await expect(
    devices
      .getByRole("listitem")
      .filter({ hasText: "This device" })
      .getByRole("button"),
  ).toHaveCount(0);
  await expect(devices).toContainText("Laptop (sign-in 1)");
  await expect(devices).not.toContainText("twin-id");
  await devices
    .getByRole("listitem")
    .filter({ hasText: "Laptop (sign-in 2)" })
    .getByRole("button")
    .click();
  const confirm = dialog(page, "Sign out on the selected device?");
  await expect(confirm).toContainText(email);
  await expect(confirm).toContainText("Laptop (sign-in 2)");
  await expect(confirm).toContainText("all of this account’s workspaces");
  await expect(button(page, "Cancel")).toBeFocused();
  expect(await requests(page)).toEqual([
    { action: "session", email },
    listSessions,
  ]);
  await button(page, "Sign out").click();
}

for (const [kind, message] of [
  ["sessionEnded", "The selected sign-in has ended."],
  ["sessionChanged", "That sign-in is no longer available."],
  ["timeout", "The selected sign-in is no longer active."],
] as const) {
  test(`chooser checks only the reviewed sign-in and keeps a replacement after ${kind}`, async ({
    page,
  }) => {
    await reviewSession(
      page,
      kind === "timeout" ? { error: { reason: kind } } : { reply: { kind } },
      listed(replacement, remote),
    );
    const devices = dialog(page, "Signed-in devices");
    await expect(devices).toContainText(message);
    await expect(devices).toContainText("Laptop (sign-in 3)");
    await expect(devices).toContainText("Laptop (sign-in 1)");
    await expect(devices).not.toContainText("Laptop (sign-in 2)");
    expect((await requests(page)).slice(2)).toEqual([endSession, listSessions]);
  });
}

test("an ambiguous caller cannot be used to sign out a device", async ({
  page,
}) => {
  await start(page, true, {
    session: [{ reply: { kind: "session", hasSavedSession: true } }],
    listSessions: [
      {
        reply: {
          kind: "sessions",
          sessions: [caller, { ...remote, current: true }, twin],
        },
      },
      listed(twin),
    ],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await chooseAction(page, "Signed-in devices");
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t load signed-in devices.",
  );
  await button(page, "Dismiss").click();
  await expect(button(page, "Sign out")).toHaveCount(0);
  await button(page, "Refresh").click();
  await expect(button(page, "Sign out")).toBeVisible();
  expect((await requests(page)).slice(1)).toEqual([listSessions, listSessions]);
});

test("a failed check leaves sign-out unconfirmed until a read of the original session succeeds", async ({
  page,
}) => {
  await reviewSession(
    page,
    { error: { reason: "requestFailed" } },
    { error: { reason: "timeout" } },
    listed(twin, remote),
  );
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t confirm sign-out.",
  );
  await button(page, "Dismiss").click();
  await expect(button(page, "Sign out")).toHaveCount(0);
  await button(page, "Refresh").click();
  await expect(page.getByRole("alert")).toContainText("still active");
  await button(page, "Dismiss").click();
  await expect(button(page, "Sign out")).toHaveCount(2);
  expect((await requests(page)).slice(2)).toEqual([
    endSession,
    listSessions,
    listSessions,
  ]);
});

for (const [reason, message] of [
  ["busy", "Another sync action is in progress."],
  ["conflict", "Your sign-in changed."],
  ["rejected", "You don’t have permission to manage these devices."],
  ["sessionExpired", "Sign in again to see your devices."],
] as const) {
  test(`a ${reason} failure never retries or broadens sign-out`, async ({
    page,
  }) => {
    await reviewSession(page, { error: { reason } });
    await expect(page.getByRole("alert")).toContainText(message);
    await button(page, "Dismiss").click();
    if (reason === "sessionExpired")
      await expect(button(page, "Sign in")).toBeFocused();
    else if (reason === "conflict" || reason === "rejected")
      await expect(button(page, "Sign out")).toHaveCount(0);
    else await expect(button(page, "Sign out")).toHaveCount(2);
    expect((await requests(page)).slice(2)).toEqual([endSession]);
  });
}

test("a failed local sign-out keeps the address and never requests global sign-out", async ({
  page,
}) => {
  await start(page, true, {
    session: [{ reply: { kind: "session", hasSavedSession: true } }],
    signOut: [{ error: { reason: "storage" } }],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await chooseAction(page, "Sign out on this device");
  await expect(page.getByRole("alert")).toContainText(
    "could not confirm sign-out on this device",
  );
  await page.keyboard.press("Escape");
  await expect(actions(page)).toBeVisible();
  expect(await requests(page)).toEqual([
    { action: "session", email },
    { action: "signOut", email },
  ]);
});

for (const [outcome, answer, message, next] of [
  [
    "timeout",
    { error: { reason: "timeout" } },
    "could not confirm sign-out on all devices",
    "Sign out on all devices",
  ],
  [
    "expired session with cleanup pending",
    { error: { reason: "sessionExpired", credentialCleanupPending: true } },
    "could not confirm sign-out on all devices or remove",
    null,
  ],
  [
    "confirmed sign-out with cleanup pending",
    { reply: { kind: "signedOutAll", credentialCleanupPending: true } },
    "You’re signed out on all devices, but",
    null,
  ],
] as const) {
  test(`distinguishes ${outcome} after explicit sign-out confirmation`, async ({
    page,
  }) => {
    await start(page, true, {
      session: [{ reply: { kind: "session", hasSavedSession: true } }],
      signOutAll: [answer],
    });
    await enable(page);
    await signIn(page);
    await button(page, "Send code").click();
    await expect(actions(page)).toBeFocused();
    await chooseAction(page, "Sign out on all devices");
    await expect(dialog(page, "Sign out on all devices")).toContainText(email);
    expect(await requests(page)).toEqual([{ action: "session", email }]);
    await button(page, "Sign out on all devices").click();
    await expect(page.getByRole("alert")).toContainText(message);
    await page.keyboard.press("Escape");
    if (next) await expect(dialog(page, next)).toBeVisible();
    else await expect(button(page, "Sign in")).toBeFocused();
    expect(await requests(page)).toEqual([
      { action: "session", email },
      { action: "signOutAll", email },
    ]);
  });
}
