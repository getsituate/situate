import type { Page } from "@playwright/test";
import type {
  ManagementOperation,
  ManagementRequest,
} from "../../src/synchronization/management";

import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

const email = "tester@example.test";
const current = "00000000-0000-4000-8000-000000000001";
const other = "00000000-0000-4000-8000-000000000002";
const copy = "00000000-0000-4000-8000-000000000003";
const code = "012345";
const changeId = Array(32).fill(12) as number[];
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const errorDialog = (page: Page) =>
  page.getByRole("dialog", { name: "Action could not be completed" });
const revokeLabel = `Remove access for ${"garden-mac.local"}`;

test.use({ localizationMode: "real" });

async function settings(
  page: Page,
  status = "linked",
  delivery: "normal" | "pending" | "lostDeletionReceipt" = "normal",
) {
  await page.setViewportSize({ width: 1360, height: 820 });
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({
      status,
      email,
      current,
      other,
      copy,
      code,
      scope,
      changeId,
      delivery,
    }) => {
      let devices = [current, other];
      let deleted = false;
      let draft: "fence" | "code" | "deletion" | undefined;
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
        if (operation?.intent.kind === "fence") devices = [current];
        else deleted = true;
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
            case "list":
              check(!deleted);
              return {
                kind: "devices",
                devices,
                copyId: copy,
                currentDeviceId: current,
                deviceNames: {
                  [current]: "desk.example.test",
                  [other]: "garden-mac.local",
                },
              };
            case "prepareFence":
              check(
                !draft &&
                  !operation &&
                  request.deviceId === other &&
                  devices.includes(other),
              );
              draft = "fence";
              return {
                kind: "fencePrepared",
                confirmationId: token,
                deviceId: other,
              };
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
            case "confirmFence":
            case "confirmDeletion": {
              check(
                draft ===
                  (request.action === "confirmFence" ? "fence" : "deletion") &&
                  request.confirmationId === token &&
                  !operation,
              );
              draft = undefined;
              operation = {
                id: changeId,
                intent:
                  request.action === "confirmFence"
                    ? { kind: "fence", deviceId: other }
                    : { kind: "delete" },
              };
              if (delivery === "pending") throw "unconfirmed";
              const result = commit();
              if (
                delivery === "lostDeletionReceipt" &&
                request.action === "confirmDeletion"
              )
                throw "unconfirmed";
              return result;
            }
            case "lookup":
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
      current,
      other,
      copy,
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
  await button(page, "Manage synced copy").click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Sign in").click();
  await expect(
    page.getByRole("heading", { name: "Connected devices" }),
  ).toBeVisible();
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
  await expect(button(page, "Manage synced copy")).toHaveCount(0);
  expect(await requests(page)).toEqual([]);
});

test("Manage account focuses the linked address without hiding other sign-ins", async ({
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
  await button(page, "Manage account").click();
  await expect(button(page, `Account actions for ${email}`)).toBeFocused();
  await expect(button(page, `Account actions for ${another}`)).toBeVisible();
  expect(await requests(page)).toEqual([]);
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
    await button(page, "Manage synced copy").click();
    await expect(
      page.getByRole("heading", { name: "Connected devices" }),
    ).toBeVisible();
    await expect(
      page.getByRole("textbox", { name: "Email address" }),
    ).toHaveCount(0);
    expect(await requests(page)).toEqual([
      { action: "lookup", email },
      { action: "list", email },
    ]);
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

test("a busy saved sign-in check can be retried without asking for an email code", async ({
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
  await button(page, "Manage synced copy").click();
  await expect(errorDialog(page)).toContainText(
    "Couldn’t check your saved sign-ins.",
  );
  await errorDialog(page)
    .getByRole("button", { name: "Dismiss", exact: true })
    .click();
  await button(page, "Check again").click();
  await expect(
    page.getByRole("heading", { name: "Connected devices" }),
  ).toBeVisible();
});

test("an exact remote device can be removed only after confirmation, never the current device", async ({
  page,
}) => {
  await settings(page);
  await manage(page);
  const self = page
    .getByRole("listitem")
    .filter({ hasText: "desk.example.test" });
  await expect(self.getByText("This Mac", { exact: true })).toBeVisible();
  await expect(self.getByRole("button")).toHaveCount(0);
  const revoke = button(page, revokeLabel);
  await revoke.click();
  const confirmation = page.getByRole("dialog", {
    name: "Remove device access?",
  });
  await expect(confirmation).toContainText("garden-mac.local");
  await expect(confirmation).not.toContainText(other);
  expect(
    (await requests(page)).filter(({ action }) => action === "confirmFence"),
  ).toHaveLength(0);
  await confirmation
    .getByRole("button", { name: "Cancel", exact: true })
    .click();
  await expect(revoke).toBeFocused();
  await revoke.click();
  await confirmation
    .getByRole("button", { name: "Remove access", exact: true })
    .click();
  await expect(page.getByText("garden-mac.local", { exact: true })).toHaveCount(
    0,
  );
  await expect(page.getByText("This Mac", { exact: true })).toBeVisible();
  await button(page, "Done").click();
  await expect(button(page, "Done")).toHaveCount(0);
  expect((await requests(page)).slice(-3)).toEqual([
    { action: "prepareFence", email, deviceId: other },
    {
      action: "confirmFence",
      email,
      confirmationId: "00000000-0000-4000-8000-000000000004",
    },
    { action: "acknowledge", email, operationId: changeId },
  ]);
});

test("copy deletion needs a fresh verified code and a separate, cancellable confirmation", async ({
  page,
}) => {
  await settings(page, "linked", "lostDeletionReceipt");
  await manage(page);
  const remove = button(page, "Delete synced copy");
  const confirmation = page.getByRole("dialog", {
    name: "Delete synced copy?",
  });
  const verify = page.getByRole("dialog", {
    name: "Verify synced copy deletion",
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
      confirmation.getByRole("button", { name: "Delete synced copy" }),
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
    .getByRole("button", { name: "Delete synced copy", exact: true })
    .click();
  await expect(errorDialog(page)).toContainText(
    "Check the outcome before trying again.",
  );
  await errorDialog(page).getByRole("button", { name: "Dismiss" }).click();
  await button(page, "Check outcome").click();
  await expect(
    page.getByRole("status").filter({
      hasText:
        "Synced copy deleted. Local files and changes stay on their devices.",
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

test("an uncertain removal uses the standard error dialog and never blindly resends", async ({
  page,
}) => {
  await settings(page, "published", "pending");
  await manage(page);
  await button(page, revokeLabel).click();
  await page
    .getByRole("dialog", { name: "Remove device access?" })
    .getByRole("button", { name: "Remove access", exact: true })
    .click();
  await expect(errorDialog(page)).toContainText(
    "Check the outcome before trying again.",
  );
  await errorDialog(page).getByRole("button", { name: "Dismiss" }).click();
  await button(page, "Check outcome").click();
  await expect(
    page.getByRole("status").filter({
      hasText: `Couldn’t confirm that ${"garden-mac.local"} lost access.`,
    }),
  ).toBeVisible();
  expect((await requests(page)).map(({ action }) => action)).toEqual([
    "lookup",
    "list",
    "prepareFence",
    "confirmFence",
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
