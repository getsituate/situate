import type { Page } from "@playwright/test";
import { expect, test } from "./test";
import { garden, shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const email = "tester@example.test";
const copy = "f73f286f-a4c5-4470-9c94-4aae1c3d77ff";
const folder = "/Fixtures/Garden";
const confirmationId = "74db5da0-f083-4484-ae57-d68584c7659d";
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function settings(
  page: Page,
  outcome: "verified" | "unverified" | "stale",
) {
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({ copy, folder, confirmationId, outcome }) => {
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(window, "__syncSetupInvoke", () => ({
        kind: "status",
        status: "linked",
        transfer: null,
      }));
      Reflect.set(window, "__syncAccountInvoke", () => ({
        kind: "session",
        hasSavedSession: true,
      }));
      Reflect.set(
        window,
        "__syncRuntimeInvoke",
        ({ scope }: { scope: string }) => ({
          scope,
          status: {
            bindingId: "e37c6399-70fe-4232-8b12-e00e668c673a",
            phase: "paused",
            checkId: null,
            lastIntegratedAt: null,
            knownPending: true,
          },
        }),
      );
      Reflect.set(
        window,
        "__syncReconnectInvoke",
        ({ request }: { request: { action: string } }) => {
          switch (request.action) {
            case "prepare":
              if (outcome === "unverified") throw "syncReconnect.unverified";
              return { kind: "prepared", confirmationId, copy, folder };
            case "confirm":
              if (outcome === "stale") throw "syncReconnect.unverified";
              return { kind: "resumed" };
            case "cancel":
              return { kind: "cancelled" };
            default:
              throw new Error("Unexpected reconnect action");
          }
        },
      );
    },
    { copy, folder, confirmationId, outcome },
  );
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Synchronization").click();
}

async function prepare(page: Page) {
  await button(page, "Reconnect this copy").click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Use saved sign-in").click();
  await button(page, "Continue").click();
}

function requests(page: Page) {
  return page.evaluate(() => {
    const calls = Reflect.get(window, "__ipcCalls") as {
      command: string;
      args: { request: { action: string } };
    }[];
    return calls.filter(
      ({ command, args }) =>
        command === "workspace_sync_reconnect" ||
        (command === "workspace_sync_runtime" &&
          args.request.action === "resume") ||
        (command === "sync_restore" && args.request.action === "download"),
    );
  });
}

const reconnect = (request: object) => ({
  command: "workspace_sync_reconnect",
  args: { scope: garden.id, request },
});

test("reconnects a paused workspace only after reviewing its exact folder and reference", async ({
  page,
}) => {
  await settings(page, "verified");
  await prepare(page);
  const dialog = page.getByRole("dialog", { name: "Reconnect this copy" });
  await expect(dialog.getByText(folder, { exact: true })).toBeVisible();
  await expect(
    dialog.getByText("f73f 286f a4c5 4470 9c94 4aae 1c3d 77ff", {
      exact: true,
    }),
  ).toBeVisible();
  expect(await requests(page)).toEqual([
    reconnect({ action: "prepare", email }),
  ]);
  await dialog
    .getByRole("button", { name: "Resume synchronization", exact: true })
    .click();
  await expect(dialog).toHaveCount(0);
  expect(await requests(page)).toEqual([
    reconnect({ action: "prepare", email }),
    reconnect({ action: "confirm", confirmationId }),
  ]);
});

test("cancelling review leaves the workspace paused", async ({ page }) => {
  await settings(page, "verified");
  await prepare(page);
  const dialog = page.getByRole("dialog", { name: "Reconnect this copy" });
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(button(page, "Reconnect this copy")).toBeFocused();
  expect(await requests(page)).toEqual([
    reconnect({ action: "prepare", email }),
    reconnect({ action: "cancel", confirmationId }),
  ]);
});

test("an unverified copy stays paused and directs users to a separate download", async ({
  page,
}) => {
  await settings(page, "unverified");
  await prepare(page);
  await expect(
    page.getByRole("alert").filter({ hasText: "Bring a workspace from sync" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Resume synchronization", exact: true }),
  ).toHaveCount(0);
  expect(await requests(page)).toEqual([
    reconnect({ action: "prepare", email }),
  ]);
});

test("a connection that can no longer be verified does not resume", async ({
  page,
}) => {
  await settings(page, "stale");
  await prepare(page);
  const review = page.getByRole("dialog", { name: "Reconnect this copy" });
  await review
    .getByRole("button", { name: "Resume synchronization", exact: true })
    .click();
  await expect(
    page.getByRole("alert").filter({ hasText: "Bring a workspace from sync" }),
  ).toBeVisible();
  await expect(review).toHaveCount(0);
  expect(await requests(page)).toEqual([
    reconnect({ action: "prepare", email }),
    reconnect({ action: "confirm", confirmationId }),
  ]);
});
