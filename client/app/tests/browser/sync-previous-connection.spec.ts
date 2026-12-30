import type { Page } from "@playwright/test";
import type { PreviousConnection } from "../../src/synchronization/setup";
import { expect, test } from "./test";
import { garden, shellState, workspaceFixture } from "./workspace-fixture";

const previousId = "209b77ce-c741-441b-901a-403ae2144d1f";
const email = "tester@example.test";
const secondEmail = "second@example.test";
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function start(
  page: Page,
  reason: PreviousConnection["reason"] | "sessionRequired",
  saved = [email],
  busyOnFirstLocalChoice = false,
) {
  await page.setViewportSize({ width: 1360, height: 820 });
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({ previousId, reason, saved, busyOnFirstLocalChoice }) => {
      let local = false;
      let busy = busyOnFirstLocalChoice;
      let prepared = false;
      const unavailable =
        reason === "serviceChanged" || reason === "folderChanged";
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
        kind: "savedAccounts",
        emails: saved,
      }));
      Reflect.set(
        window,
        "__syncAccountInvoke",
        (request: { action: string; email: string }) => {
          if (request.action !== "session")
            throw new Error("Unexpected sign-in action");
          return {
            kind: "session",
            hasSavedSession: saved.includes(request.email),
          };
        },
      );
      Reflect.set(
        window,
        "__syncSetupInvoke",
        ({
          request,
        }: {
          request: {
            action: string;
            bindingId?: string;
            email?: string;
            reason?: string;
          };
        }) => {
          const previous = {
            bindingId: previousId,
            reason,
            ...(reason === "folderChanged"
              ? { folderCheck: "reviewed-copy" }
              : {}),
          };
          switch (request.action) {
            case "status":
              return prepared
                ? { kind: "status", status: "pending" }
                : local
                  ? { kind: "status", status: "localAfterPrevious" }
                  : unavailable
                    ? {
                        kind: "status",
                        status: "previousUnavailable",
                        previous,
                      }
                    : { kind: "status", status: "linked" };
            case "useLocal":
              if (request.bindingId !== previousId || request.reason !== reason)
                throw new Error("Unexpected connection");
              if (busy) {
                busy = false;
                throw "syncSetup.workspaceBusy";
              }
              local = true;
              return { kind: "status", status: "localAfterPrevious", previous };
            case "prepare":
              if (!local || !request.email || !saved.includes(request.email))
                throw new Error("Unexpected setup");
              prepared = true;
              return {
                kind: "key",
                key: "SYNTHETIC-RECOVERY-KEY",
                confirmationId: "77113a57-a10e-4312-a450-92dba84fdc37",
              };
            case "cancel":
              return { kind: "cancelled" };
            default:
              throw new Error("Unexpected setup action");
          }
        },
      );
      let checkId = 0;
      let phase =
        reason === "sessionRequired" ? "signInRequired" : "unavailable";
      const runtimeStatus = () => ({
        bindingId: previousId,
        phase,
        reason: phase === "unavailable" ? reason : undefined,
        checkId: checkId || null,
        lastIntegratedAt: 1_700_000_000_000,
        knownPending: false,
      });
      Reflect.set(
        window,
        "__syncRuntimeInvoke",
        (
          {
            scope,
            request,
          }: { scope: string; request: { action: string; email?: string } },
          emit: (name: string, value: unknown) => void,
        ) => {
          if (unavailable || local) return { scope, status: null };
          const changed = () =>
            emit("workspace-sync-runtime-changed", {
              scope,
              status: runtimeStatus(),
            });
          if (
            request.action === "resume" &&
            reason === "sessionRequired" &&
            request.email === saved[0]
          ) {
            phase = "quiet";
            changed();
          } else if (
            request.action === "syncNow" &&
            reason === "accessUnknown"
          ) {
            checkId++;
            phase = "checking";
            changed();
            Reflect.set(window, "__finishAccessCheck", (hasAccess: boolean) => {
              phase = hasAccess ? "quiet" : "unavailable";
              changed();
            });
          } else if (request.action !== "status")
            throw new Error("Unexpected runtime request");
          return { scope, status: runtimeStatus() };
        },
      );
    },
    { previousId, reason, saved, busyOnFirstLocalChoice },
  );
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Synchronization").click();
}

async function mutations(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: {
          request?: {
            action: string;
            bindingId?: string;
            email?: string;
            reason?: string;
          };
        };
      }[]
    )
      .filter(
        ({ command, args }) =>
          ["workspace_sync_setup", "sync_account"].includes(command) &&
          args.request &&
          !["status", "session", "savedAccounts"].includes(args.request.action),
      )
      .map(({ args }) => args.request!),
  );
}

test.use({ localizationMode: "real" });

test("keeps an unavailable connection separate from saved sign-in and requires a separate new upload", async ({
  page,
}) => {
  await start(page, "serviceChanged", [email, secondEmail]);
  await expect(
    page.getByRole("heading", { name: "Previous synchronization unavailable" }),
  ).toBeVisible();
  await expect(
    page.getByText(
      `This service doesn’t have the previous sync connection for ${garden.name}.`,
    ),
  ).toBeVisible();
  await expect(button(page, "Continue setup")).toHaveCount(0);
  await page
    .getByRole("navigation", { name: "Settings categories" })
    .getByRole("button", { name: "Situate account" })
    .click();
  const account = page.getByRole("region", { name: "Situate account" });
  await expect(account.getByRole("listitem")).toHaveText([email, secondEmail]);
  await account
    .getByRole("button", { name: `Account actions for ${secondEmail}` })
    .click();
  await page.getByRole("menuitem", { name: "Sign in with a new code" }).click();
  await expect(page.getByRole("dialog")).toContainText(secondEmail);
  await button(page, "Cancel").click();
  await button(page, "Synchronization").click();
  expect(await mutations(page)).toEqual([]);

  await button(page, "Keep working locally").click();
  const confirm = page.getByRole("dialog", {
    name: "Use this workspace locally?",
  });
  await expect(confirm.getByText(garden.display)).toBeVisible();
  await confirm.getByRole("button", { name: "Cancel" }).click();
  expect(await mutations(page)).toEqual([]);
  await button(page, "Keep working locally").click();
  await confirm.getByRole("button", { name: "Keep working locally" }).click();
  await expect(button(page, "Set up synchronization again")).toBeVisible();
  expect(await mutations(page)).toEqual([
    { action: "useLocal", bindingId: previousId, reason: "serviceChanged" },
  ]);

  await button(page, "Set up synchronization again").click();
  await page.getByRole("button", { name: secondEmail, exact: true }).click();
  const recovery = page.getByRole("dialog", { name: "Save a recovery key" });
  await expect(
    recovery.getByText(`Situate account: ${secondEmail}`),
  ).toBeVisible();
  await expect(
    recovery.getByText(`Local folder: ${garden.display}`),
  ).toBeVisible();
  await expect(
    recovery.getByText(/changes that exist only in the previous online copy/i),
  ).toBeVisible();
  await expect(
    recovery.getByRole("button", { name: "Start upload" }),
  ).toBeDisabled();
  await recovery.getByRole("button", { name: "Close" }).click();
  await expect(recovery).not.toBeVisible();
  expect((await mutations(page)).map(({ action }) => action)).toEqual([
    "useLocal",
    "prepare",
    "cancel",
  ]);
});

test("a replacement folder requires its own confirmed local choice before a new setup", async ({
  page,
}) => {
  await start(page, "folderChanged");
  await expect(
    page.getByText(
      "This folder is a different copy of the workspace. It can’t use the previous sync connection.",
    ),
  ).toBeVisible();
  await expect(button(page, "Continue setup")).toHaveCount(0);
  await expect(button(page, "Set up synchronization again")).toHaveCount(0);
  await button(page, "Keep working locally").click();
  const confirm = page.getByRole("dialog", {
    name: "Use this workspace locally?",
  });
  await expect(confirm.getByText(garden.display)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(confirm).not.toBeVisible();
  expect(await mutations(page)).toEqual([]);
  await button(page, "Keep working locally").click();
  await confirm.getByRole("button", { name: "Keep working locally" }).click();
  await expect(button(page, "Set up synchronization again")).toBeVisible();
  expect(await mutations(page)).toEqual([
    {
      action: "useLocal",
      bindingId: previousId,
      reason: "folderChanged",
      folderCheck: "reviewed-copy",
    },
  ]);
  await button(page, "Set up synchronization again").click();
  await button(page, email).click();
  const key = page.getByRole("dialog", { name: "Save a recovery key" });
  await expect(key.getByText(`Local folder: ${garden.display}`)).toBeVisible();
  await expect(
    key.getByRole("button", { name: "Start upload" }),
  ).toBeDisabled();
});

test("an unconfirmed switch to local use keeps the previous connection and offers a private report", async ({
  page,
}) => {
  await start(page, "folderChanged");
  await page.evaluate(() => {
    const setup = Reflect.get(window, "__syncSetupInvoke");
    Reflect.set(
      window,
      "__syncSetupInvoke",
      (args: { request: { action: string } }) => {
        if (args.request.action === "useLocal")
          throw "syncSetup.useLocalFailed";
        return setup(args);
      },
    );
  });
  const action = button(page, "Keep working locally");
  await action.click();
  await page
    .getByRole("dialog")
    .getByRole("button", { name: "Keep working locally" })
    .click();
  const failed = page.getByRole("dialog", {
    name: "Oops. Something went wrong.",
  });
  await expect(failed).toContainText(
    "Couldn’t confirm the switch to local use.",
  );
  await button(page, "Report a problem").click();
  const report = page.getByRole("dialog", { name: "Review problem report" });
  await report.getByText("Technical details", { exact: true }).click();
  await expect(report).toContainText("Code: syncSetup.useLocalFailed");
  for (const value of [previousId, "reviewed-copy", garden.display, email])
    await expect(report).not.toContainText(value);
  await button(page, "Keep working").click();
  await expect(action).toBeFocused();
  await expect(button(page, "Set up synchronization again")).toHaveCount(0);
  expect(await mutations(page)).toHaveLength(1);
});

test("a busy local-use action leaves the connection visible and can be retried", async ({
  page,
}) => {
  await start(page, "serviceChanged", [], true);
  const confirm = page.getByRole("dialog", {
    name: "Use this workspace locally?",
  });
  await button(page, "Keep working locally").click();
  await confirm.getByRole("button", { name: "Keep working locally" }).click();
  const error = page
    .getByRole("dialog")
    .filter({ has: page.getByRole("alert") });
  await expect(error.getByRole("alert")).toHaveText(
    "Another sync action is in progress. Try again when it’s finished.",
  );
  await error.getByRole("button", { name: "Dismiss" }).click();
  await expect(button(page, "Keep working locally")).toBeFocused();
  await button(page, "Keep working locally").click();
  await confirm.getByRole("button", { name: "Keep working locally" }).click();
  await expect(button(page, "Set up synchronization again")).toBeVisible();
  expect(await mutations(page)).toEqual([
    { action: "useLocal", bindingId: previousId, reason: "serviceChanged" },
    { action: "useLocal", bindingId: previousId, reason: "serviceChanged" },
  ]);
});

test("a failed access check does not claim deletion or request another sign-in", async ({
  page,
}) => {
  await start(page, "accessUnknown");
  await button(page, "Check access").click();
  await expect(
    page.getByRole("heading", { name: "Checking for changes" }),
  ).toBeVisible();
  await expect(button(page, "Delete online copy")).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, "__finishAccessCheck")(false));
  const error = page
    .getByRole("dialog")
    .filter({ has: page.getByRole("alert") });
  await expect(error.getByRole("alert")).toHaveText(
    "Couldn’t check whether you can still sync this workspace.",
  );
  await error.getByRole("button", { name: "Dismiss" }).click();
  await expect(button(page, "Sign in to Situate")).toHaveCount(0);
  await button(page, "Check access").click();
  await page.evaluate(() => Reflect.get(window, "__finishAccessCheck")(true));
  await expect(page.getByRole("heading", { name: "Up to date" })).toBeVisible();
  expect(await mutations(page)).toEqual([]);
});

test("signing in to the linked account resumes the original connection", async ({
  page,
}) => {
  await start(page, "sessionRequired");
  await expect(
    page.getByRole("heading", { name: "Sign in to continue syncing" }),
  ).toBeVisible();
  await expect(button(page, "Sign in to manage the online copy")).toHaveCount(
    0,
  );
  await expect(button(page, "Delete online copy")).toHaveCount(0);
  await button(page, "Sign in to Situate").click();
  await expect(page.getByRole("heading", { name: "Up to date" })).toBeVisible();
  expect(await mutations(page)).toEqual([]);
});

for (const [reason, description] of [
  [
    "accountChanged",
    "Sign in with the account you used to sync this workspace.",
  ],
  [
    "accessUnknown",
    "Couldn’t check whether you can still sync this workspace.",
  ],
  [
    "accountDeleted",
    "The account that synchronized this workspace was deleted.",
  ],
] as const) {
  test(`shows ${reason} without requiring sign-in to keep the folder local`, async ({
    page,
  }) => {
    await start(page, reason, []);
    await expect(page.getByText(description)).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "Setup incomplete" }),
    ).toHaveCount(0);
    await button(page, "Keep working locally").click();
    await page
      .getByRole("dialog", { name: "Use this workspace locally?" })
      .getByRole("button", { name: "Keep working locally" })
      .click();
    await expect(button(page, "Set up synchronization again")).toBeVisible();
    expect(await mutations(page)).toEqual([
      { action: "useLocal", bindingId: previousId, reason },
    ]);
  });
}
