import type { Page } from "@playwright/test";
import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

const email = "tester@example.test";
const key = "SYNTHETIC-RECOVERY-KEY";
const confirmationId = "209b77ce-c741-441b-901a-403ae2144d1f";
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function settings(
  page: Page,
  optedIn: boolean,
  available: boolean,
  initialStatus = "local",
) {
  await page.setViewportSize({ width: 1360, height: 820 });
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({ available, optedIn, key, confirmationId, initialStatus }) => {
      let status = initialStatus;
      let failedUpload = false;
      Reflect.set(window, "__syncPilotPreference", () => optedIn);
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
        "__syncSetupInvoke",
        (
          {
            request,
            progress,
          }: {
            request: { action: string; confirmationId?: string };
            progress?: {
              onmessage: (value: { uploaded: number; total: number }) => void;
            };
          },
          published: () => void,
        ) => {
          switch (request.action) {
            case "status":
              return { kind: "status", status: available ? status : null };
            case "prepare":
              status = "pending";
              return failedUpload
                ? { kind: "resume" }
                : { kind: "key", key, confirmationId };
            case "cancel":
              return { kind: "cancelled" };
            case "startUpload":
            case "resumeUpload":
              if (
                request.action === "startUpload" &&
                request.confirmationId !== confirmationId
              )
                throw new Error("Missing confirmation for the displayed key");
              progress?.onmessage({ uploaded: 12_000_000, total: 12_000_000 });
              return new Promise((resolve, reject) => {
                Reflect.set(
                  window,
                  "__finishSetupUpload",
                  (success: boolean) => {
                    if (success) {
                      status = "published";
                      published();
                      resolve({ kind: "published" });
                    } else {
                      failedUpload = true;
                      reject("syncSetup.uploadUnconfirmed");
                    }
                  },
                );
              });
            default:
              throw new Error("Unexpected setup request");
          }
        },
      );
    },
    { available, optedIn, key, confirmationId, initialStatus },
  );
  await page.goto("/");
  await button(page, "Settings").click();
  await expect(
    page.getByRole("navigation", { name: "Settings categories" }),
  ).toBeVisible();
}

async function useAccount(page: Page, start: string) {
  await button(page, start).click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Use saved sign-in").click();
  await button(page, "Continue").click();
}

async function actions(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { request: { action: string } };
      }[]
    )
      .filter(({ command }) => command === "workspace_sync_setup")
      .map(({ args }) => args.request.action),
  );
}

async function finish(page: Page, success: boolean) {
  await page.evaluate(
    (result) => Reflect.get(window, "__finishSetupUpload")(result),
    success,
  );
}

test.use({ localizationMode: "real" });

for (const [label, optedIn, available] of [
  ["opted out", false, true],
  ["without a native setup service", true, false],
] as const) {
  test(`workspace synchronization is hidden ${label}`, async ({ page }) => {
    await settings(page, optedIn, available);
    if (optedIn) await expect.poll(() => actions(page)).toContain("status");
    await expect(button(page, "Synchronization")).toHaveCount(0);
  });
}

test("closing the recovery key dialog does not authorize an upload", async ({
  page,
}) => {
  await settings(page, true, true);
  await page.setViewportSize({ width: 840, height: 600 });
  await button(page, "Synchronization").click();
  await useAccount(page, "Set up synchronization");
  const dialog = page.getByRole("dialog", { name: "Save a recovery key" });
  await dialog
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText(key)).toHaveCount(0);
  await expect(button(page, "Continue setup")).toBeFocused();
  expect(await actions(page)).toEqual(["status", "prepare", "cancel"]);
});

test("an attached copy is not offered a second setup", async ({ page }) => {
  await settings(page, true, true, "linked");
  await button(page, "Synchronization").click();
  await expect(
    page.getByRole("heading", { name: "Linked to a synced copy" }),
  ).toBeVisible();
  await expect(button(page, "Set up synchronization")).toHaveCount(0);
  await expect(button(page, "Continue setup")).toHaveCount(0);
});

test("first upload requires the displayed key, resumes without redisplaying it, and waits for publication", async ({
  page,
}) => {
  await settings(page, true, true);
  await button(page, "Synchronization").click();
  await expect(
    page.getByRole("heading", { name: "Only on this device" }),
  ).toBeVisible();
  await useAccount(page, "Set up synchronization");
  const keyDialog = page.getByRole("dialog", { name: "Save a recovery key" });
  await expect(keyDialog.getByText(key)).toBeVisible();
  await expect(button(page, "Start upload")).toBeDisabled();
  expect(await actions(page)).not.toContain("startUpload");
  await keyDialog
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await button(page, "Start upload").click();
  const progress = page.getByRole("progressbar", { name: "Upload progress" });
  await expect(progress).toHaveAttribute("aria-valuenow", "12000000");
  await expect(page.getByText(key)).toHaveCount(0);
  await expect(page.getByText("First upload complete")).toHaveCount(0);
  await finish(page, false);
  const error = page.getByRole("dialog", {
    name: "Action could not be completed",
  });
  await expect(error).toContainText("Could not confirm the upload.");
  await button(page, "Dismiss").click();
  await useAccount(page, "Continue setup");
  await expect(
    page.getByRole("dialog", { name: "Resume upload" }),
  ).toBeVisible();
  await expect(page.getByText(key)).toHaveCount(0);
  await button(page, "Resume upload").click();
  await expect(progress).toHaveAttribute("aria-valuetext", "12 of 12 MB");
  await button(page, "Appearance").click();
  await expect(progress).toHaveCount(0);
  await finish(page, true);
  await button(page, "Synchronization").click();
  await expect(
    page.getByRole("heading", { name: "First upload complete" }),
  ).toBeVisible();
  expect(
    (await actions(page)).filter((action) => action.endsWith("Upload")),
  ).toEqual(["startUpload", "resumeUpload"]);
});
