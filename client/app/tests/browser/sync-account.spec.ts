import type { Page } from "@playwright/test";
import { expect, test } from "./test";
import { workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const email = "tester@example.test";
const challengeId = "a".repeat(32);
const menu = (page: Page) =>
  page.getByRole("button", { name: "Application actions" });
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const dialog = (page: Page, name: string) =>
  page.getByRole("dialog", { name, exact: true });

type Answer = { reply: object } | { error: object } | { defer: object };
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
        const answer = answers[request.action]?.shift();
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
        args: { request: object };
      }[]
    )
      .filter(({ command }) => command === "sync_account")
      .map(({ args }) => args.request),
  );
}

async function experimental(page: Page) {
  await menu(page).click();
  await page.getByRole("menuitem", { name: "Experimental Features" }).click();
  return dialog(page, "Experimental Features");
}

async function signIn(page: Page) {
  await menu(page).click();
  await page.getByRole("menuitem", { name: "Sign in to Situate" }).click();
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

test(
  "discloses pilot risks before enabling on a supported build",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await start(page, true);
    await menu(page).click();
    await expect(
      page.getByRole("menuitem", { name: "Sign in to Situate" }),
    ).toHaveCount(0);
    await page.getByRole("menuitem", { name: "Experimental Features" }).click();
    const features = dialog(page, "Experimental Features");
    await expect(
      features.getByText(
        "Server copies may be reset or deleted during the pilot.",
        { exact: false },
      ),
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
      page.getByRole("menuitem", { name: "Sign in to Situate" }),
    ).toBeVisible();
    expect(await requests(page)).toEqual([]);
  },
);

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
    page.getByRole("menuitem", { name: "Sign in to Situate" }),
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
    page.getByRole("menuitem", { name: "Sign in to Situate" }),
  ).toHaveCount(0);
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
  await page.getByLabel("Email code").fill("001234");
  await button(page, "Verify code").click();
  await expect(page.getByRole("alert")).toContainText("code wasn’t accepted");
  await page.keyboard.press("Escape");
  await expect(page.getByLabel("Email code")).toHaveValue("001234");
  await button(page, "Verify code").click();
  await expect(dialog(page, "Create a Situate account")).toBeVisible();
  await button(page, "Back").click();
  await expect(dialog(page, "Sign in to Situate")).toBeVisible();
  await button(page, "Send code").click();
  await page.getByLabel("Email code").fill("003456");
  await button(page, "Verify code").click();
  await button(page, "Create account").click();
  const account = dialog(page, "Situate account");
  await expect(account).toContainText(
    `A sign-in for ${email} is saved on this device.`,
  );
  await expect(account).toContainText(
    "Workspace synchronization is not available.",
  );
  await button(page, "Close").click();
  await expect(menu(page)).toBeFocused();
  expect(await requests(page)).toEqual([
    { action: "requestCode", email },
    { action: "verifyCode", email, challengeId, code: "001234" },
    { action: "verifyCode", email, challengeId, code: "001234" },
    { action: "cancel" },
    { action: "requestCode", email },
    { action: "verifyCode", email, challengeId, code: "003456" },
    { action: "confirmCreation", email, challengeId },
  ]);
});

test("cancels a pending code request without advancing after a late response", async ({
  page,
}) => {
  await start(page, true, {
    requestCode: [{ defer: { kind: "codeSent", challengeId } }],
    cancel: [{ reply: { kind: "cancelled" } }],
  });
  await enable(page);
  await signIn(page);
  await button(page, "Send code").click();
  await expect(button(page, "Send code")).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog(page, "Sign in to Situate")).not.toBeVisible();
  await page.evaluate(() => Reflect.get(window, "__finishSyncRequest")());
  await signIn(page);
  await expect(dialog(page, "Sign in to Situate")).toBeVisible();
  expect(await requests(page)).toEqual([
    { action: "requestCode", email },
    { action: "cancel" },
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
    await button(page, "Use saved sign-in").click();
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
