import type { Page } from "@playwright/test";
import type { RestartRequest } from "../../src/synchronization/restart";
import { expect, test } from "./test";
import { garden, shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const email = "tester@example.test";
const folder = "/Fixtures/Garden source";
const copy = "f73f286f-a4c5-4470-9c94-4aae1c3d77ff";
const successor = "59a80e5c-937e-46ef-a90d-735b743979fa";
const preview = "32147df5-4eee-4e8d-a30c-02d54aba4602";
const keyConfirmation = "00000000-0000-4000-8000-000000000001";
const replaceConfirmation = "e37c6399-70fe-4232-8b12-e00e668c673a";
const key = "SYNTHETIC-RESTART-KEY";
const code = "680412";
const start = "Restart sync from a local copy";
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function settings(
  page: Page,
  outcome:
    | "success"
    | "uploadInterrupted"
    | "uncertain"
    | "previewRejected"
    | "pending" = "success",
) {
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({
      copy,
      successor,
      folder,
      preview,
      keyConfirmation,
      replaceConfirmation,
      key,
      code,
      email,
      scope,
      outcome,
    }) => {
      let phase = outcome === "pending" ? "unconfirmed" : "new";
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(window, "__syncSetupInvoke", () => ({
        kind: "status",
        status: "linked",
        transfer: null,
      }));
      Reflect.set(
        window,
        "__syncAccountInvoke",
        (request: { action: string }) => {
          if (request.action !== "session")
            throw new Error("Unexpected sign-in action");
          return { kind: "session", hasSavedSession: true };
        },
      );
      Reflect.set(
        window,
        "__syncRestartInvoke",
        ({
          scope: selected,
          request,
        }: {
          scope: string;
          request: RestartRequest;
        }) => {
          if (
            selected !== scope ||
            ("email" in request && request.email !== email)
          )
            throw new Error("Wrong workspace or account");
          switch (request.action) {
            case "preview":
              if (outcome === "previewRejected")
                throw new Error("Folder cannot be verified");
              return { kind: "preview", copy, folder, preview };
            case "cancelPreview":
              if (phase === "keyShown") phase = "new";
              return { kind: "cancelled" };
            case "prepare":
              if (request.preview !== preview) throw new Error("Wrong preview");
              if (phase === "unconfirmed")
                return { kind: "cutoverUnconfirmed" };
              if (phase !== "new") throw new Error("No second key");
              phase = "keyShown";
              return {
                kind: "recoveryKey",
                successor,
                key,
                confirmation: keyConfirmation,
              };
            case "confirmSaved":
              if (
                phase !== "keyShown" ||
                request.confirmation !== keyConfirmation
              )
                throw new Error("Wrong key confirmation");
              phase = "upload";
              if (outcome === "uploadInterrupted")
                throw new Error("Upload interrupted");
              phase = "ready";
              return { kind: "readyForCode", successor };
            case "sendCode":
              if (phase !== "ready") throw new Error("Upload not ready");
              phase = "codeSent";
              return { kind: "codeRequested", successor };
            case "verifyCode":
              if (phase !== "codeSent" || request.code !== code)
                throw new Error("Wrong restart code");
              phase = "verified";
              return {
                kind: "readyToReplace",
                successor,
                confirmation: replaceConfirmation,
              };
            case "confirmReplacement":
              if (
                phase !== "verified" ||
                request.confirmation !== replaceConfirmation
              )
                throw new Error("Wrong replacement confirmation");
              if (outcome === "uncertain") {
                phase = "unconfirmed";
                throw new Error("Reply lost after submission");
              }
              return { kind: "rebound", successor };
            case "resume":
              if (phase === "unconfirmed")
                return { kind: "cutoverUnconfirmed" };
              if (phase !== "upload") throw new Error("No saved upload");
              phase = "ready";
              return { kind: "readyForCode", successor };
            case "retryOriginal":
              if (phase !== "unconfirmed") throw new Error("No saved cutover");
              phase = "new";
              return { kind: "originalRetained" };
          }
        },
      );
    },
    {
      copy,
      successor,
      folder,
      preview,
      keyConfirmation,
      replaceConfirmation,
      key,
      code,
      email,
      scope: garden.id,
      outcome,
    },
  );
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Synchronization").click();
}

async function signIn(page: Page) {
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Sign in").click();
}

async function review(page: Page) {
  await button(page, "What the recovery key does").click();
  await button(page, start).click();
  const dialog = page.getByRole("dialog", { name: "Restart synchronization?" });
  await expect(dialog.getByText(folder, { exact: true })).toBeVisible();
  await expect(
    dialog.getByText(
      /changes that exist only in the old online copy won’t be recovered/i,
    ),
  ).toBeVisible();
  return dialog;
}

async function saveKey(page: Page) {
  const dialog = await review(page);
  await dialog.getByRole("button", { name: "Continue", exact: true }).click();
  await signIn(page);
  const save = page.getByRole("dialog", { name: "Save the new recovery key" });
  await expect(save.getByText(key, { exact: true })).toBeVisible();
  await expect(
    save.getByRole("button", { name: "Start upload" }),
  ).toBeDisabled();
  return save;
}

async function upload(page: Page) {
  const dialog = await saveKey(page);
  await dialog
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await dialog.getByRole("button", { name: "Start upload" }).click();
  await expect(page.getByText(key, { exact: true })).toHaveCount(0);
}

async function verify(page: Page, enter: string) {
  await page
    .getByRole("textbox", { name: "Email code", exact: true })
    .fill(enter);
  await button(page, "Verify code").click();
}

async function requests(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { scope: string; request: RestartRequest };
      }[]
    )
      .filter(({ command }) => command === "workspace_sync_restart")
      .map(({ args }) => args),
  );
}

const scoped = (request: RestartRequest) => ({ scope: garden.id, request });

test("restarts only after folder review, one key display, a fresh code and a separate replacement confirmation", async ({
  page,
}) => {
  await settings(page);
  await upload(page);
  await expect(button(page, "Send restart code")).toBeVisible();
  expect(await requests(page)).toEqual([
    scoped({ action: "preview" }),
    scoped({ action: "prepare", email, preview }),
    scoped({ action: "confirmSaved", email, confirmation: keyConfirmation }),
  ]);
  await button(page, "Send restart code").click();
  await verify(page, "000000");
  await expect(
    page.getByRole("alert").filter({ hasText: "Couldn’t verify the code" }),
  ).toBeVisible();
  await button(page, "Dismiss").click();
  await verify(page, code);
  const replace = page.getByRole("dialog", {
    name: "Replace the old online copy?",
  });
  await expect(replace.getByText(folder, { exact: true })).toBeVisible();
  expect((await requests(page)).slice(3)).toEqual([
    scoped({ action: "sendCode", email }),
    scoped({ action: "verifyCode", email, code: "000000" }),
    scoped({ action: "verifyCode", email, code }),
  ]);
  await replace
    .getByRole("button", { name: "Replace online copy", exact: true })
    .click();
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "Synchronization restarted from this workspace." }),
  ).toBeVisible();
  expect((await requests(page)).at(-1)).toEqual(
    scoped({
      action: "confirmReplacement",
      email,
      confirmation: replaceConfirmation,
    }),
  );
});

test("cancelling the final confirmation does not replace the old copy", async ({
  page,
}) => {
  await settings(page);
  await upload(page);
  await button(page, "Send restart code").click();
  await verify(page, code);
  const dialog = page.getByRole("dialog", {
    name: "Replace the old online copy?",
  });
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(button(page, "Send restart code")).toBeVisible();
  expect((await requests(page)).slice(3)).toEqual([
    scoped({ action: "sendCode", email }),
    scoped({ action: "verifyCode", email, code }),
    scoped({ action: "cancelPreview" }),
  ]);
});

test("an unverified folder never offers a restart", async ({ page }) => {
  await settings(page, "previewRejected");
  await button(page, "What the recovery key does").click();
  await button(page, start).click();
  await expect(
    page.getByRole("alert").filter({
      hasText: "Couldn’t check which synced workspace belongs to this folder.",
    }),
  ).toBeVisible();
  expect(await requests(page)).toEqual([scoped({ action: "preview" })]);
});

test("cancelling while the new key is shown discards the preview without uploading", async ({
  page,
}) => {
  await settings(page);
  const dialog = await saveKey(page);
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(page.getByText(key, { exact: true })).toHaveCount(0);
  await expect(
    page.getByRole("heading", { name: "Recovery key", exact: true }),
  ).toBeFocused();
  expect(await requests(page)).toEqual([
    scoped({ action: "preview" }),
    scoped({ action: "prepare", email, preview }),
    scoped({ action: "cancelPreview" }),
  ]);
});

test("resumes an interrupted upload without redisplaying the key or sending a code early", async ({
  page,
}) => {
  await settings(page, "uploadInterrupted");
  await upload(page);
  await expect(
    page
      .getByRole("alert")
      .filter({ hasText: "Couldn’t confirm that the upload is ready." }),
  ).toBeVisible();
  await button(page, "Dismiss").click();
  await expect(button(page, "Send restart code")).toHaveCount(0);
  await button(page, "Resume upload").click();
  await signIn(page);
  await expect(button(page, "Send restart code")).toBeVisible();
  await expect(page.getByText(key, { exact: true })).toHaveCount(0);
  expect((await requests(page)).map(({ request }) => request.action)).toEqual([
    "preview",
    "prepare",
    "confirmSaved",
    "resume",
  ]);
});

test("an uncertain replacement offers a result check separately from retrying the original", async ({
  page,
}) => {
  await settings(page, "uncertain");
  await upload(page);
  await button(page, "Send restart code").click();
  await verify(page, code);
  await button(page, "Replace online copy").click();
  await expect(
    page
      .getByRole("alert")
      .filter({ hasText: "Your local workspace is still available." }),
  ).toBeVisible();
  await button(page, "Dismiss").click();
  await expect(button(page, start)).toHaveCount(0);
  await button(page, "Check result").click();
  await signIn(page);
  await button(page, "Dismiss").click();
  expect((await requests(page)).map(({ request }) => request.action)).toEqual([
    "preview",
    "prepare",
    "confirmSaved",
    "sendCode",
    "verifyCode",
    "confirmReplacement",
    "resume",
  ]);
  await button(page, "Retry replacing the online copy").click();
  await signIn(page);
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "The restart didn’t replace the online copy." }),
  ).toBeVisible();
  await expect(button(page, start)).toBeVisible();
  expect((await requests(page)).at(-1)).toEqual(
    scoped({ action: "retryOriginal", email }),
  );
});

test("Settings discovers a previously submitted replacement without showing a new key", async ({
  page,
}) => {
  await settings(page, "pending");
  const dialog = await review(page);
  await dialog.getByRole("button", { name: "Continue", exact: true }).click();
  await signIn(page);
  await button(page, "Dismiss").click();
  await expect(button(page, "Check result")).toBeVisible();
  await expect(page.getByText(key, { exact: true })).toHaveCount(0);
  expect(await requests(page)).toEqual([
    scoped({ action: "preview" }),
    scoped({ action: "prepare", email, preview }),
  ]);
});
