import type { Page } from "@playwright/test";
import type {
  ChooserOwner,
  ChooserSelection,
} from "../../src/synchronization/chooserManagement";
import type { ManagementRequest } from "../../src/synchronization/management";

import type { CopySelection } from "../../src/synchronization/restore";
import { expect, test } from "./test";
import { garden, workspaceFixture } from "./workspace-fixture";

const owner = {
  account: "00000000-0000-4000-8000-000000000001",
  device: "00000000-0000-4000-8000-000000000002",
};
const otherOwner = {
  account: "00000000-0000-4000-8000-000000000003",
  device: "00000000-0000-4000-8000-000000000004",
};
const copy = "00000000-0000-4000-8000-000000000005";
const remaining = "00000000-0000-4000-8000-000000000006";
const remoteDevice = "00000000-0000-4000-8000-000000000007";
const email = "tester@example.test";
const otherEmail = "other@example.test";
const code = "012345";
const token = "00000000-0000-4000-8000-000000000008";
const operation = Array<number>(32).fill(19);
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const error = (page: Page) =>
  page.getByRole("dialog", { name: "Action could not be completed" });

type FixtureRequest =
  | { action: "catalog"; email: string; after?: string; owner?: ChooserOwner }
  | ({ action: "manage"; request: ManagementRequest } & ChooserSelection)
  | { action: "checkDeletion"; email: string; owner: ChooserOwner }
  | {
      action: "acknowledgeDeletion";
      email: string;
      owner: ChooserOwner;
      operationId: number[];
    };

test.use({ localizationMode: "real" });

async function install(page: Page) {
  await workspaceFixture(page, {
    ready: true,
    mobile: false,
    known: [garden],
    open: [],
    current: null,
    failures: [],
    error: null,
  });
  await page.addInitScript(
    ({
      copy,
      remaining,
      owner,
      otherOwner,
      email,
      otherEmail,
      remoteDevice,
      code,
      token,
      operation,
    }) => {
      let deletionStep = 0;
      const marker = "fixture-chooser-deletion";
      const serverDeleted = () => sessionStorage.getItem(marker) !== null;
      const check = (condition: boolean) => {
        if (!condition)
          throw new Error("Unexpected chooser management request");
      };
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(window, "__syncAccountInvoke", () => ({
        kind: "session",
        hasSavedSession: true,
      }));
      Reflect.set(
        window,
        "__syncRestoreInvoke",
        (request: {
          action: string;
          selected?: CopySelection;
          after?: string;
          account?: string;
          device?: string;
          email?: string;
        }) => {
          if (request.action === "availability")
            return { kind: "availability", available: true };
          if (request.action === "catalog") {
            check(
              request.email === email &&
                request.account === owner.account &&
                request.device === owner.device,
            );
            if (!request.after)
              return {
                kind: "catalog",
                ...owner,
                copies: [remaining],
                approvingDevices: {},
                next: remaining,
              };
            check(request.after === remaining);
            return {
              kind: "catalog",
              ...owner,
              copies: [copy],
              approvingDevices: { [copy]: [remoteDevice] },
              deviceNames: { [remoteDevice]: "garden-mac.local" },
              next: null,
            };
          }
          check(
            request.action === "access" &&
              request.email === email &&
              request.selected?.account === owner.account &&
              request.selected?.device === owner.device &&
              request.selected?.copy === copy,
          );
          return { kind: "access", unlocked: false };
        },
      );
      Reflect.set(
        window,
        "__syncChooserManagementInvoke",
        (request: FixtureRequest) => {
          if (request.action === "manage") {
            check(
              request.owner.account === owner.account &&
                request.owner.device === owner.device,
            );
            check(request.copyId === copy);
            const action = request.request;
            check(!("email" in action) || action.email === email);
            switch (action.action) {
              case "lookup":
                return { kind: "idle" };
              case "startDeletion":
                check(deletionStep === 0 && !serverDeleted());
                deletionStep = 1;
                return {
                  kind: "deletionCode",
                  challengeId: token,
                  expiresAt: 4_102_444_800,
                };
              case "verifyDeletionCode":
                check(
                  deletionStep === 1 &&
                    action.challengeId === token &&
                    action.code === code,
                );
                deletionStep = 2;
                return { kind: "deletionVerified", confirmationId: token };
              case "confirmDeletion":
                check(
                  deletionStep === 2 &&
                    action.confirmationId === token &&
                    !serverDeleted(),
                );
                deletionStep = 3;
                sessionStorage.setItem(marker, "unconfirmed");
                throw "unconfirmed";
              default:
                throw new Error("Unexpected copy operation");
            }
          }
          check(request.email === email || request.email === otherEmail);
          const identity = request.email === email ? owner : otherOwner;
          if (request.owner)
            check(
              request.owner.account === identity.account &&
                request.owner.device === identity.device,
            );
          if (request.action === "catalog") {
            return {
              kind: "catalog",
              owner: identity,
              workspaceNames: {
                [copy]: "Garden log",
                [remaining]: "Archive notes",
              },
              copies:
                request.email !== email
                  ? []
                  : serverDeleted()
                    ? [remaining]
                    : [copy, remaining],
              next: null,
            };
          }
          if (request.action === "acknowledgeDeletion") {
            check(
              sessionStorage.getItem(marker) === "committed" &&
                request.email === email &&
                request.operationId.join() === operation.join(),
            );
            sessionStorage.setItem(marker, "acknowledged");
            return { kind: "acknowledged" };
          }
          const status = sessionStorage.getItem(marker);
          if (!status || status === "acknowledged" || request.email !== email)
            return { kind: "noPendingDeletion" };
          const original = { id: operation, intent: { kind: "delete" } };
          const outcome =
            status === "committed"
              ? {
                  kind: "resolved",
                  operation: original,
                  outcome: { kind: "committed" },
                }
              : { kind: "pending", operation: original };
          return { kind: "deletion", copyId: copy, outcome };
        },
      );
    },
    {
      copy,
      remaining,
      owner,
      otherOwner,
      email,
      otherEmail,
      remoteDevice,
      code,
      token,
      operation,
    },
  );
  await page.goto("/");
}

async function open(page: Page) {
  await button(page, "Application actions").click();
  await page
    .getByRole("menuitem", { name: "Synchronization", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Synchronization", exact: true }),
  ).toBeVisible();
}

async function signIn(
  page: Page,
  address = email,
  entry = "Sign in to Situate",
) {
  await button(page, entry).click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(address);
  await button(page, "Sign in").click();
  await expect(
    page.getByRole("heading", { name: "Synced workspaces", exact: true }),
  ).toBeVisible();
}

async function calls(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { request: FixtureRequest };
      }[]
    )
      .filter(({ command }) => command === "sync_chooser_management")
      .map(({ args }) => args.request),
  );
}

test("chooses between saved accounts without requesting a code or listing the other account", async ({
  page,
}) => {
  await page.addInitScript(
    ({ email, otherEmail }) => {
      Reflect.set(window, "__syncSavedAccountsInvoke", () => ({
        kind: "savedAccounts",
        emails: [otherEmail, email],
      }));
    },
    { email, otherEmail },
  );
  await install(page);
  await open(page);
  const picker = page.getByRole("dialog", { name: "Choose an account" });
  await expect(
    picker.getByRole("button", { name: otherEmail, exact: true }),
  ).toBeVisible();
  expect(await calls(page)).toEqual([]);
  await picker.getByRole("button", { name: email, exact: true }).click();
  await expect(button(page, `Manage ${"Garden log"}`)).toBeVisible();
  expect(await calls(page)).toEqual([
    { action: "catalog", email },
    { action: "checkDeletion", email, owner },
  ]);
  await button(page, "Manage account").click();
  await expect(button(page, `Account actions for ${email}`)).toBeFocused();
  await expect(button(page, `Account actions for ${otherEmail}`)).toBeVisible();
});

test("chooser checks only the selected copy without listing devices", async ({
  page,
}) => {
  await install(page);
  await open(page);
  await signIn(page);
  await expect(button(page, `Manage ${"Garden log"}`)).toBeVisible();
  await expect(button(page, `Manage ${"Archive notes"}`)).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "Connected devices" }),
  ).toHaveCount(0);
  expect((await calls(page)).map(({ action }) => action)).toEqual([
    "catalog",
    "checkDeletion",
  ]);
  await button(page, `Manage ${"Garden log"}`).click();
  await expect(button(page, "Delete online copy")).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "Connected devices" }),
  ).toHaveCount(0);
  expect((await calls(page)).slice(2)).toEqual([
    {
      action: "manage",
      owner,
      copyId: copy,
      request: { action: "lookup", email },
    },
  ]);
});

test("download before deletion opens only the selected copy and does not request deletion", async ({
  page,
}) => {
  await install(page);
  await open(page);
  await signIn(page);
  await expect(button(page, `Manage ${"Archive notes"}`)).toBeVisible();
  await button(page, `Manage ${"Garden log"}`).click();
  await button(page, "Delete online copy").click();
  const confirmation = page.getByRole("dialog", {
    name: "Delete online copy?",
  });
  await confirmation
    .getByRole("button", { name: "Download a copy first" })
    .click();
  await expect(
    page.getByRole("heading", { name: "Unlock this workspace" }),
  ).toBeVisible();
  await expect(
    page.locator(".restore-selection").getByText("Garden log", { exact: true }),
  ).toBeVisible();
  await page
    .getByRole("combobox", { name: "Which device already has this workspace?" })
    .click();
  await expect(
    page.getByRole("option", { name: "desk.example.test" }),
  ).toHaveCount(0);
  await page.getByRole("option", { name: "garden-mac.local" }).click();
  expect(
    await page.evaluate(() =>
      (
        Reflect.get(window, "__ipcCalls") as {
          command: string;
          args: { request: { action: string } };
        }[]
      )
        .filter(
          ({ command, args }) =>
            command === "sync_restore" &&
            args.request.action !== "availability",
        )
        .map(({ args }) => args.request),
    ),
  ).toEqual([
    { action: "access", email, selected: { ...owner, copy } },
    { action: "catalog", email, ...owner },
    { action: "catalog", email, ...owner, after: remaining },
  ]);
  await button(page, "Use recovery key").click();
  await expect(
    page.getByText("Workspace recovery key", { exact: true }),
  ).toBeVisible();
  await button(page, "Back").click();
  await button(page, "Back").click();
  await expect(
    page.getByRole("heading", { name: "Synchronization", exact: true }),
  ).toBeVisible();
  await expect(confirmation).toHaveCount(0);
  expect(
    (await calls(page))
      .filter((call) => call.action === "manage")
      .map(({ request }) => request.action),
  ).toEqual(["lookup"]);
});

test("chooser reopens an unconfirmed deletion by native receipt without a catalog row or resending", async ({
  page,
}) => {
  await install(page);
  await open(page);
  await signIn(page);
  await button(page, `Manage ${"Garden log"}`).click();
  await button(page, "Delete online copy").click();
  const confirmation = page.getByRole("dialog", {
    name: "Delete online copy?",
  });
  await expect(confirmation).toContainText("Garden log");
  await confirmation
    .getByRole("button", { name: "Continue to verification" })
    .click();
  const verify = page.getByRole("dialog", {
    name: "Verify online copy deletion",
  });
  await verify.getByRole("textbox", { name: "Email code" }).fill(code);
  await verify.getByRole("button", { name: "Verify code" }).click();
  await expect(confirmation).toBeVisible();
  await confirmation
    .getByRole("button", { name: "Delete online copy", exact: true })
    .click();
  await expect(error(page)).toContainText(
    "Check the outcome before trying again.",
  );
  await page.reload();
  await open(page);
  await signIn(page);
  const previous = page.getByRole("region", { name: "Last deletion request" });
  await expect(button(page, `Manage ${"Garden log"}`)).toHaveCount(0);
  await expect(button(page, `Manage ${"Archive notes"}`)).toBeVisible();
  await expect(previous).toContainText("Garden log");
  await expect(previous.getByRole("status")).toHaveText(
    "Deletion is not confirmed.",
  );
  await expect(button(page, "Retry the change")).toHaveCount(0);
  await signIn(page, otherEmail, "Choose a sign-in");
  await expect(button(page, `Manage ${"Garden log"}`)).toHaveCount(0);
  await expect(previous).toHaveCount(0);
  await signIn(page, email, "Choose a sign-in");
  await expect(previous).toContainText("Garden log");
  await page.evaluate(() =>
    sessionStorage.setItem("fixture-chooser-deletion", "committed"),
  );
  await previous
    .getByRole("button", { name: "Check outcome", exact: true })
    .click();
  await expect(previous.getByRole("status")).toContainText(
    "Online copy deleted.",
  );
  await previous.getByRole("button", { name: "Done", exact: true }).click();
  await expect(previous).toHaveCount(0);
  expect((await calls(page)).map(({ action }) => action)).toEqual([
    "catalog",
    "checkDeletion",
    "catalog",
    "checkDeletion",
    "catalog",
    "checkDeletion",
    "checkDeletion",
    "acknowledgeDeletion",
  ]);
});
