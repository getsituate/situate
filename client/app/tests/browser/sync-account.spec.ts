import type { Page } from "@playwright/test";
import { syncName } from "../../src/synchronization/sync-names";
import { expect, test } from "./test";
import { workspaceFixture } from "./workspace-fixture";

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
    mobile: false,
    known: [],
    open: [],
    current: null,
    failures: [],
    error: null,
  });
  await page.addInitScript((answers) => {
    Reflect.set(
      window,
      "__syncAccountInvoke",
      (request: { action: string }) => {
        const answer =
          request.action === "session" && !answers.session
            ? { reply: { kind: "session", hasSavedSession: false } }
            : answers[request.action]?.shift();
        if (!answer)
          throw new Error(`Unexpected sync action: ${request.action}`);
        if ("error" in answer) throw answer.error;
        if ("defer" in answer) {
          return new Promise((resolve) => {
            Reflect.set(window, "__finishSyncRequest", () =>
              resolve(answer.defer),
            );
          });
        }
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
  outcome: "deleted" | "sessionExpired" = "deleted",
) {
  await page.addInitScript(
    ({ account, device, copy, flow, outcome }) => {
      Reflect.set(
        window,
        "__syncAccountDeletionInvoke",
        (request: { action: string }) => {
          switch (request.action) {
            case "review":
              return { kind: "review", account, device, copies: [copy], flow };
            case "sendCode":
              return { kind: "codeSent" };
            case "verifyCode":
              return { kind: "verified" };
            case "confirm":
              if (outcome === "sessionExpired")
                throw { reason: "sessionExpired" };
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
            return { kind: "catalog", account, device, copies: [copy] };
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
  await button(page, "Sign in").click();
  await button(page, "Delete account").click();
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

for (const outcome of ["deleted", "sessionExpired"] as const) {
  test(`confirms account deletion separately and handles ${outcome} without retrying`, async ({
    page,
  }) => {
    await openDeletion(page, outcome);
    const review = dialog(page, "Delete Situate account?");
    await expect(review).toContainText(email);
    await expect(
      review.getByRole("list", { name: "Workspaces that will stop syncing" }),
    ).toContainText(syncName(deletionCopy));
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
      await expect(dialog(page, "Situate account")).toBeVisible();
    } else await expect(menu(page)).toBeFocused();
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

async function signIn(page: Page) {
  await menu(page).click();
  await page.getByRole("menuitem", { name: "Situate account" }).click();
  const field = page.getByLabel("Email address");
  await expect(field).toHaveAccessibleDescription(
    "We’ll email you a code if you aren’t already signed in on this device.",
  );
  await field.fill(email);
}

async function enable(page: Page) {
  await experimental(page);
  await button(page, "Enable on this device").click();
  await expect(
    page.getByText("You can now sign in from the workspace chooser menu."),
  ).toBeVisible();
  await button(page, "Close").click();
}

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

test("enables the pilot without a configured service and explains why sign-in cannot start", async ({
  page,
}) => {
  await start(page, true, {
    session: [{ error: { reason: "notConfigured" } }],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Sign in").click();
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
  await button(page, "Sign in").click();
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
  await expect(
    dialog(page, "Sign in to Situate").getByRole("button"),
  ).toHaveCount(2);
  await button(page, "Sign in").click();
  await expect(dialog(page, "Situate account")).toBeVisible();
  expect(await requests(page)).toEqual([{ action: "session", email }]);
  await button(page, "Sign in with a new code").click();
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
  await button(page, "Sign in").click();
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
  await button(page, "Sign in").click();
  await page.getByLabel("Email code").fill("003456");
  await button(page, "Verify code").click();
  await button(page, "Create account").click();
  const account = dialog(page, "Situate account");
  await expect(account).toContainText(
    `A sign-in for ${email} is saved on this device.`,
  );
  await expect(account).toContainText(
    "Signing in here does not set up synchronization for any workspace.",
  );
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
  await button(page, "Sign in").click();
  await expect(button(page, "Sign in")).toBeDisabled();
  await page.waitForFunction(
    () => typeof Reflect.get(window, "__finishSyncRequest") === "function",
  );
  await page.keyboard.press("Escape");
  await expect(dialog(page, "Sign in to Situate")).not.toBeVisible();
  await page.evaluate(() => Reflect.get(window, "__finishSyncRequest")());
  await signIn(page);
  await expect(dialog(page, "Sign in to Situate")).toBeVisible();
  await button(page, "Sign in").click();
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
    await button(page, "Sign in").click();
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
  await expect(dialog(page, "Situate account")).toBeVisible();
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
  await button(page, "Sign in").click();
  await page.getByLabel("Email code").fill("123456");
  await button(page, "Verify code").click();
  await button(page, "Create account").click();
  await expect(page.getByRole("alert")).toContainText(
    "could not confirm account creation. Request a new code",
  );
  await page.keyboard.press("Escape");
  await expect(button(page, "Sign in")).toBeEnabled();
  await expect(button(page, "Create account")).toHaveCount(0);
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
    "Sign in to Situate",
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
    await button(page, "Sign in").click();
    await expect(dialog(page, "Situate account")).toBeVisible();
    await button(page, "Sign out on all devices").click();
    await expect(dialog(page, "Sign out on all devices")).toContainText(email);
    expect(await requests(page)).toEqual([{ action: "session", email }]);
    await button(page, "Sign out on all devices").click();
    await expect(page.getByRole("alert")).toContainText(message);
    await page.keyboard.press("Escape");
    if (next) await expect(dialog(page, next)).toBeVisible();
    else await expect(menu(page)).toBeFocused();
    expect(await requests(page)).toEqual([
      { action: "session", email },
      { action: "signOutAll", email },
    ]);
  });
}
