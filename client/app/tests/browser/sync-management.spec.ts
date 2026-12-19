import type { Page } from "@playwright/test";
import type {
  ManagementOperation,
  ManagementRequest,
} from "../../src/synchronization/management";

import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

const email = "tester@example.test";
const code = "012345";
const changeId = Array(32).fill(12) as number[];
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const errorDialog = (page: Page) =>
  page.getByRole("dialog", { name: "Action could not be completed" });

test.use({ localizationMode: "real" });

async function settings(
  page: Page,
  status = "linked",
  delivery:
    | "normal"
    | "pending"
    | "lostDeletionReceipt"
    | "priorRejection"
    | "offline"
    | "busy"
    | "expired" = "normal",
) {
  await page.setViewportSize({ width: 1360, height: 820 });
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({ status, email, code, scope, changeId, delivery }) => {
      let reads = 0;
      let draft: "code" | "deletion" | undefined;
      let operation: ManagementOperation | undefined;
      let committed = false;
      const token = "00000000-0000-4000-8000-000000000004";
      const challenge = "00000000-0000-4000-8000-000000000005";
      const receipt = () => ({
        kind: "resolved",
        operation,
        outcome: { kind: "committed" },
      });
      const check = (assertion: boolean) => {
        if (!assertion) throw new Error("Unexpected management request");
      };
      const commit = () => {
        committed = true;
        return receipt();
      };
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(
        window,
        "__syncAccountInvoke",
        (request: { action: string; email: string }) => {
          check(request.action === "session" && request.email === email);
          return { kind: "session", hasSavedSession: true };
        },
      );
      Reflect.set(window, "__syncSetupInvoke", () => ({
        kind: "status",
        status,
      }));
      Reflect.set(
        window,
        "__syncManagementInvoke",
        (args: { scope: string; request: ManagementRequest }) => {
          const request = args.request;
          check(
            args.scope === scope &&
              (!("email" in request) || request.email === email),
          );
          switch (request.action) {
            case "startDeletion":
              check(!draft && !operation);
              draft = "code";
              return {
                kind: "deletionCode",
                challengeId: challenge,
                expiresAt: 4_102_444_800,
              };
            case "verifyDeletionCode":
              check(draft === "code" && request.challengeId === challenge);
              if (request.code !== code) throw "rejected";
              draft = "deletion";
              return { kind: "deletionVerified", confirmationId: token };
            case "cancel":
              check(request.id === (draft === "code" ? challenge : token));
              draft = undefined;
              return { kind: "cancelled" };
            case "confirmDeletion": {
              check(
                draft === "deletion" &&
                  request.confirmationId === token &&
                  !operation,
              );
              draft = undefined;
              operation = {
                id: changeId,
                intent: { kind: "delete" },
              };
              if (delivery === "pending") throw "unconfirmed";
              const result = commit();
              if (delivery === "lostDeletionReceipt") throw "unconfirmed";
              return result;
            }
            case "lookup":
              if (delivery === "busy" && reads++ === 0) throw "busy";
              if (delivery === "expired") throw "sessionExpired";
              if (delivery === "offline" && reads++ < 2) throw "unavailable";
              if (delivery === "priorRejection")
                return {
                  kind: "resolved",
                  operation: { id: changeId, intent: { kind: "delete" } },
                  outcome: { kind: "rejected", reason: "unusableProof" },
                };
              return !operation
                ? { kind: "idle" }
                : committed
                  ? receipt()
                  : { kind: "pending", operation };
            case "retryOriginal":
              check(
                !!operation &&
                  JSON.stringify(request.operationId) ===
                    JSON.stringify(changeId),
              );
              return commit();
            case "acknowledge":
              check(
                committed &&
                  !!operation &&
                  JSON.stringify(request.operationId) ===
                    JSON.stringify(changeId),
              );
              operation = undefined;
              return { kind: "acknowledged" };
          }
        },
      );
    },
    {
      status,
      email,
      code,
      scope: shellState.current!.id,
      changeId,
      delivery,
    },
  );
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Synchronization").click();
}

async function manage(page: Page) {
  await button(page, "Sign in to manage the online copy").click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Sign in").click();
  await expect(button(page, "Delete online copy")).toBeVisible();
}

async function requests(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { request: ManagementRequest };
      }[]
    )
      .filter(({ command }) => command === "workspace_sync_management")
      .map(({ args }) => args.request),
  );
}

test("copy management is absent until the workspace has a synced copy", async ({
  page,
}) => {
  await settings(page, "local");
  await expect(button(page, "Set up synchronization")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Online copy" })).toHaveCount(
    0,
  );
  expect(await requests(page)).toEqual([]);
});

test("only the linked address is used to manage a copy; account settings still list all sign-ins", async ({
  page,
}) => {
  const another = "another@example.test";
  await page.addInitScript(
    ({ scope, email, another }) => {
      Reflect.set(
        window,
        "__syncSavedAccountsInvoke",
        (request: { scope?: string }) => ({
          kind: "savedAccounts",
          emails: request.scope === scope ? [email] : [another, email],
        }),
      );
    },
    { scope: shellState.current!.id, email, another },
  );
  await settings(page);
  const card = page.locator(".sync-status-card");
  await expect(card.getByText(email, { exact: true })).toBeVisible();
  await expect(card).not.toContainText(another);
  await expect(button(page, "Manage account")).toHaveCount(0);
  await expect(button(page, "Delete online copy")).toBeVisible();
  expect(await requests(page)).toEqual([{ action: "lookup", email }]);
  await button(page, "Situate account").click();
  await expect(button(page, `Account actions for ${email}`)).toBeVisible();
  await expect(button(page, `Account actions for ${another}`)).toBeVisible();
});

test("opens copy management with the linked sign-in after the window reloads", async ({
  page,
}) => {
  await page.addInitScript(
    ({ scope, email }) => {
      Reflect.set(
        window,
        "__syncSavedAccountsInvoke",
        (request: { scope?: string }) => {
          if (request.scope !== scope)
            throw new Error("Missing linked workspace scope");
          return { kind: "savedAccounts", emails: [email] };
        },
      );
    },
    { scope: shellState.current!.id, email },
  );
  await settings(page);

  for (const reload of [false, true]) {
    if (reload) {
      await page.reload();
      await button(page, "Settings").click();
      await button(page, "Synchronization").click();
    }
    await expect(button(page, "Delete online copy")).toBeVisible();
    await expect(
      page.getByRole("textbox", { name: "Email address" }),
    ).toHaveCount(0);
    expect(await requests(page)).toEqual([{ action: "lookup", email }]);
    const attempted = await page.evaluate(() =>
      (
        Reflect.get(window, "__ipcCalls") as {
          command: string;
          args: { request: { action: string } };
        }[]
      )
        .filter(({ command }) => command === "sync_account")
        .map(({ args }) => args.request.action),
    );
    expect(attempted).toEqual(["savedAccounts"]);
  }
});

test("a previous rejection waits for an explicit outcome check", async ({
  page,
}) => {
  await page.addInitScript(
    (email) =>
      Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
        kind: "savedAccounts",
        emails: [email],
      })),
    email,
  );
  await settings(page, "linked", "priorRejection");
  await expect(button(page, "Check outcome")).toBeVisible();
  await expect(errorDialog(page)).toHaveCount(0);
  await expect(button(page, "Delete online copy")).toHaveCount(0);
  expect(await requests(page)).toEqual([{ action: "lookup", email }]);
  await button(page, "Check outcome").click();
  await expect(errorDialog(page)).toContainText(
    "The online copy wasn’t deleted.",
  );
  await button(page, "Dismiss").click();
  await expect(button(page, "Done")).toBeVisible();
  expect((await requests(page)).map((r) => r.action)).toEqual([
    "lookup",
    "lookup",
  ]);
});

test("waits for a busy linked sign-in without asking for an email code", async ({
  page,
}) => {
  await page.addInitScript((email) => {
    let checks = 0;
    Reflect.set(window, "__syncSavedAccountsInvoke", () => {
      if (checks++ === 0) throw { reason: "busy" };
      return { kind: "savedAccounts", emails: [email] };
    });
    Reflect.set(window, "__syncAccountInvoke", () => {
      throw new Error("The client must not request a sign-in code");
    });
  }, email);
  await settings(page);
  await expect(errorDialog(page)).toHaveCount(0);
  await expect(button(page, "Sign in to manage the online copy")).toHaveCount(
    0,
  );
  await expect(button(page, "Delete online copy")).toBeVisible();
});

for (const [state, checks] of [
  ["offline", 3],
  ["busy", 2],
  ["expired", 1],
] as const) {
  test(`copy lookup handles ${state} status without opening a dialog or changing access`, async ({
    page,
  }) => {
    await page.addInitScript(
      (email) =>
        Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
          kind: "savedAccounts",
          emails: [email],
        })),
      email,
    );
    await settings(page, "linked", state);
    if (state === "offline") {
      await expect(page.locator(".sync-status-card bdi")).toHaveText(email);
      await expect(
        page.getByText("Online copy unavailable.", { exact: true }),
      ).toBeVisible();
      await expect(button(page, "Delete online copy")).toHaveCount(0);
      await expect(errorDialog(page)).toHaveCount(0);
      await button(page, "Check again").click();
      await expect(errorDialog(page)).toContainText(
        "Couldn’t check the online copy",
      );
      await button(page, "Dismiss").click();
      await button(page, "Check again").click();
    }
    if (state === "expired") {
      await expect(
        button(page, "Sign in to manage the online copy"),
      ).toBeVisible();
      await expect(button(page, "Delete online copy")).toHaveCount(0);
      await expect(page.locator(".sync-status-card bdi")).toHaveCount(0);
    } else {
      await expect(button(page, "Delete online copy")).toBeVisible();
    }
    await expect(page.getByRole("dialog")).toHaveCount(0);
    expect((await requests(page)).map((r) => r.action)).toEqual(
      Array(checks).fill("lookup"),
    );
  });
}

test("copy deletion needs a fresh verified code and a separate, cancellable confirmation", async ({
  page,
}) => {
  await settings(page, "linked", "lostDeletionReceipt");
  await manage(page);
  const remove = button(page, "Delete online copy");
  const confirmation = page.getByRole("dialog", {
    name: "Delete online copy?",
  });
  const verify = page.getByRole("dialog", {
    name: "Verify online copy deletion",
  });
  const field = verify.getByRole("textbox", {
    name: "Email code",
    exact: true,
  });
  const verifyCode = verify.getByRole("button", {
    name: "Verify code",
    exact: true,
  });
  const start = async () => {
    await remove.click();
    await expect(confirmation).toContainText(
      /Local files and changes that haven’t synced stay/,
    );
    await expect(
      confirmation.getByRole("button", { name: "Delete online copy" }),
    ).toHaveCount(0);
    await confirmation
      .getByRole("button", { name: "Continue to verification" })
      .click();
    await expect(field).toBeFocused();
  };
  await start();
  await field.fill("000000");
  await verifyCode.click();
  await expect(verify.getByText(/deletion code wasn’t accepted/)).toBeVisible();
  await field.fill(code);
  await verifyCode.click();
  await expect(confirmation).toBeVisible();
  await confirmation
    .getByRole("button", { name: "Cancel", exact: true })
    .click();
  await expect(remove).toBeFocused();
  expect(
    (await requests(page)).filter(({ action }) => action === "confirmDeletion"),
  ).toHaveLength(0);
  await start();
  await field.fill(code);
  await verifyCode.click();
  await confirmation
    .getByRole("button", { name: "Delete online copy", exact: true })
    .click();
  await expect(errorDialog(page)).toContainText(
    "Check the outcome before trying again.",
  );
  await errorDialog(page).getByRole("button", { name: "Dismiss" }).click();
  await button(page, "Check outcome").click();
  await expect(
    page.getByRole("status").filter({
      hasText:
        "Online copy deleted. Local files and changes stay on their devices.",
    }),
  ).toBeVisible();
  await expect(button(page, "Workspace menu")).toBeVisible();
  expect(
    (await requests(page)).filter(({ action }) => action === "confirmDeletion"),
  ).toHaveLength(1);
  expect(
    (await requests(page)).some(({ action }) => action === "retryOriginal"),
  ).toBe(false);
});

test("an uncertain deletion uses the standard error dialog and never blindly resends", async ({
  page,
}) => {
  await settings(page, "published", "pending");
  await manage(page);
  await button(page, "Delete online copy").click();
  await button(page, "Continue to verification").click();
  await page.getByLabel("Email code").fill(code);
  await button(page, "Verify code").click();
  await page
    .getByRole("dialog", { name: "Delete online copy?" })
    .getByRole("button", { name: "Delete online copy" })
    .click();
  await expect(errorDialog(page)).toContainText(
    "Check the outcome before trying again.",
  );
  await errorDialog(page).getByRole("button", { name: "Dismiss" }).click();
  await button(page, "Check outcome").click();
  await expect(
    page.getByRole("status").filter({
      hasText: "Deletion is not confirmed.",
    }),
  ).toBeVisible();
  expect((await requests(page)).map(({ action }) => action)).toEqual([
    "lookup",
    "startDeletion",
    "verifyDeletionCode",
    "confirmDeletion",
    "lookup",
  ]);
  await button(page, "Retry the change").click();
  await expect(button(page, "Done")).toBeVisible();
  expect((await requests(page)).at(-1)).toEqual({
    action: "retryOriginal",
    email,
    operationId: changeId,
  });
});
