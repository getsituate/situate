import type { Page } from "@playwright/test";
import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

const email = "tester@example.test";
const key = "SYNTHETIC-RECOVERY-KEY";
const operation = Array.from({ length: 32 }, (_, index) => index);
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function openSettings(page: Page, hasPending = false, busyReads = 0) {
  await page.setViewportSize({ width: 1360, height: 820 });
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({ hasPending, key, operation, busyReads }) => {
      let pending = hasPending;
      let preview: string | undefined;
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(window, "__syncSetupInvoke", () => ({
        kind: "status",
        status: hasPending ? null : "linked",
      }));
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
        "__syncReplacementInvoke",
        ({
          request,
        }: {
          request: {
            action: string;
            attemptId?: string;
            operationId?: number[];
          };
        }) => {
          switch (request.action) {
            case "status":
              if (busyReads-- > 0) throw "busy";
              return pending
                ? { kind: "pending", operationId: operation }
                : { kind: "ready" };
            case "prepare":
              if (pending || preview || !request.attemptId)
                throw new Error("Preview unavailable");
              preview = request.attemptId;
              return { kind: "key", key, expiresInSeconds: 300 };
            case "cancel":
              if (request.attemptId === preview) preview = undefined;
              return { kind: "cancelled" };
            case "confirmSaved":
              if (!preview || request.attemptId !== preview)
                throw new Error("Wrong preview");
              preview = undefined;
              pending = true;
              return { kind: "unconfirmed" };
            case "check":
            case "retryOriginal":
              if (!pending || request.operationId?.join() !== operation.join())
                throw new Error("Wrong operation");
              if (request.action === "check") return { kind: "unconfirmed" };
              pending = false;
              return { kind: "committed" };
            default:
              throw new Error("Unexpected replacement request");
          }
        },
      );
    },
    { hasPending, key, operation, busyReads },
  );
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Synchronization").click();
}

async function useAccount(page: Page, action: string) {
  await button(page, action).click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Sign in").click();
}

async function requests(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: {
          scope: string;
          request: {
            action: string;
            attemptId?: string;
            operationId?: number[];
          };
        };
      }[]
    )
      .filter(({ command }) => command === "workspace_sync_replacement")
      .map(({ args }) => args),
  );
}

test.use({ localizationMode: "real" });

test("replacing recovery requires confirmation and retries the original after an uncertain result", async ({
  page,
}) => {
  await openSettings(page);
  await useAccount(page, "Replace recovery key");
  const dialog = page.getByRole("dialog", {
    name: "Save the new recovery key",
  });
  await expect(dialog.getByText(key, { exact: true })).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Replace recovery key" }),
  ).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect
    .poll(async () =>
      (await requests(page)).map(({ request }) => request.action),
    )
    .toContain("cancel");
  expect(
    (await requests(page)).map(({ request }) => request.action),
  ).not.toContain("confirmSaved");

  await useAccount(page, "Replace recovery key");
  await dialog
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await dialog.getByRole("button", { name: "Replace recovery key" }).click();
  await expect(page.getByText(key, { exact: true })).toHaveCount(0);
  await button(page, "Dismiss").click();
  await expect(
    page.getByText(
      "Keep any copies of the old and new recovery keys until you know which one is active.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(button(page, "Replace recovery key")).toHaveCount(0);
  await useAccount(page, "Check which key works");
  await button(page, "Dismiss").click();
  await expect(page.getByText(key, { exact: true })).toHaveCount(0);
  await useAccount(page, "Retry replacing the key");
  await expect(
    page.getByText("The new recovery key is ready to use.", {
      exact: true,
    }),
  ).toBeVisible();
  const invoked = await requests(page);
  expect(new Set(invoked.map(({ scope }) => scope)).size).toBe(1);
  expect(
    invoked.filter(({ request }) => request.action === "prepare"),
  ).toHaveLength(2);
  expect(
    invoked.filter(({ request }) => request.action === "confirmSaved"),
  ).toHaveLength(1);
  expect(
    invoked
      .filter(({ request }) => request.operationId)
      .map(({ request }) => [request.action, request.operationId]),
  ).toEqual([
    ["check", operation],
    ["retryOriginal", operation],
  ]);
});

test("the recovery key stays available when status reads contend with the device list", async ({
  page,
}) => {
  await openSettings(page, false, 2);
  await expect(button(page, "Replace recovery key")).toBeVisible();
  await expect
    .poll(async () =>
      (await requests(page)).map(({ request }) => request.action),
    )
    .toEqual(["status", "status", "status", "status"]);
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("a pending replacement remains accessible without a setup status", async ({
  page,
}) => {
  await openSettings(page, true);
  await expect(button(page, "Check which key works")).toBeVisible();
  await expect(button(page, "Replace recovery key")).toHaveCount(0);
  await useAccount(page, "Retry replacing the key");
  await expect(
    page.getByText("The new recovery key is ready to use.", {
      exact: true,
    }),
  ).toBeVisible();
  expect((await requests(page)).map(({ request }) => request.action)).toEqual([
    "status",
    "status",
    "retryOriginal",
  ]);
});
