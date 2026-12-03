import type { Page } from "@playwright/test";
import { expect, test } from "./test";
import { garden, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const owner = {
  account: "65a12ee6-d0e1-4aba-8e00-ea9500d42fee",
  device: "27ed868a-a1c3-4f4f-9654-78e46015d2ad",
};
const copy = "f73f286f-a4c5-4470-9c94-4aae1c3d77ff";
const other = "4fc216a3-4fa2-4e20-b071-c52b5ca3c27b";
const email = "tester@example.test";
const parent = {
  id: "chosen-parent",
  name: "Documents",
  display: "/Documents",
};
const path = "/Documents/Restored garden";
const button = (page: Page, name: string | RegExp) =>
  page.getByRole("button", { name });

async function start(page: Page, pilot = true, available = true) {
  await workspaceFixture(
    page,
    {
      ready: true,
      mobile: false,
      known: [garden],
      open: [],
      current: null,
      failures: [],
      error: null,
    },
    { parent },
  );
  await page.addInitScript(
    ({ owner, copy, other, pilot, available }) => {
      Reflect.set(window, "__syncPilotPreference", () => pilot);
      Reflect.set(window, "__syncAccountInvoke", () => ({
        kind: "session",
        hasSavedSession: true,
      }));
      let downloads = 0;
      Reflect.set(
        window,
        "__syncRestoreInvoke",
        (request: { action: string; key?: string }) => {
          switch (request.action) {
            case "availability":
              return { kind: "availability", available };
            case "catalog":
              return {
                kind: "catalog",
                ...owner,
                copies: [other, copy],
                next: null,
              };
            case "access":
              return { kind: "access", unlocked: false };
            case "unlock":
              if (request.key === "wrong key") throw "syncRestore.keyRejected";
              return { kind: "access", unlocked: true };
            case "download":
              if (downloads++ === 0) throw "native.workspace.folder.exists";
              if (downloads === 2) throw "syncRestore.interrupted";
              return new Promise((resolve) => {
                Reflect.set(window, "__confirmInstalled", () =>
                  resolve({ kind: "opened" }),
                );
              });
            default:
              throw new Error("Unexpected restore action");
          }
        },
      );
    },
    { owner, copy, other, pilot, available },
  );
  await page.goto("/");
}

async function requests(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { request: { action: string } };
      }[]
    )
      .filter(({ command }) => command === "sync_restore")
      .map(({ args }) => args.request),
  );
}

for (const [pilot, available] of [
  [false, true],
  [true, false],
] as const) {
  test(`keeps restore out of the chooser when ${pilot ? "unsupported" : "opted out"}`, async ({
    page,
  }) => {
    await start(page, pilot, available);
    await expect(button(page, /^Open a workspace/)).toBeVisible();
    if (pilot)
      await expect
        .poll(async () => (await requests(page))[0]?.action)
        .toBe("availability");
    await expect(button(page, /Bring a workspace from sync/)).toHaveCount(0);
  });
}

test("restores the selected copy only after explicit download and resumes the same folder", async ({
  page,
}) => {
  await start(page);
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Use saved sign-in").click();
  await button(page, "Continue").click();
  await expect(
    page.getByRole("heading", { name: "Synced workspaces" }),
  ).toBeVisible();
  await expect(
    page.getByRole("listitem").getByText(/^[0-9a-f]{8}-[0-9a-f]{4}$/u),
  ).toHaveText(["4fc216a3-c27b", "f73f286f-77ff"]);
  await button(page, "Select workspace f73f286f-77ff").click();
  await page.getByText("Can’t unlock this workspace?", { exact: true }).click();
  await expect(
    page.getByText(/Signing in doesn’t unlock the workspace/),
  ).toBeVisible();
  await button(page, "Use recovery key").click();
  const key = page.getByLabel("Workspace recovery key");
  await expect(key).toBeFocused();
  await key.fill("wrong key");
  await button(page, "Unlock").click();
  await expect(key).toHaveAccessibleDescription(
    /couldn’t unlock the selected workspace/,
  );
  await expect(key).toHaveValue("");
  await key.fill("saved fixture recovery key");
  await button(page, "Unlock").click();
  await page.getByLabel("New folder name").fill("Restored garden");
  await expect(page.getByText(path, { exact: true })).toBeVisible();
  expect((await requests(page)).map(({ action }) => action)).toEqual([
    "availability",
    "catalog",
    "access",
    "unlock",
    "unlock",
  ]);
  await button(page, "Download and open").click();
  await expect(page.getByRole("alert")).toContainText(/already exists/);
  await page.keyboard.press("Escape");
  await expect(button(page, "Download and open")).toBeVisible();
  await button(page, "Download and open").click();
  await expect(page.getByRole("alert")).toContainText(
    /Resume to check the same folder/,
  );
  await page.keyboard.press("Escape");
  await expect(
    page.getByRole("heading", { name: "Download paused" }),
  ).toBeVisible();
  await expect(page.getByText(path, { exact: true })).toBeVisible();
  await expect(button(page, "Resume download")).toBeFocused();
  await button(page, "Resume download").click();
  await expect(
    page.getByRole("progressbar", { name: "Downloading workspace" }),
  ).toBeVisible();
  await expect(button(page, /^Open a workspace/)).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, "__confirmInstalled")());
  await expect(
    page.getByRole("heading", { name: "Bring a workspace from sync" }),
  ).not.toBeVisible();
  expect(
    (await requests(page)).filter(({ action }) => action === "download"),
  ).toEqual(
    Array.from({ length: 3 }, () => ({
      action: "download",
      email,
      selected: { ...owner, copy },
      parent: parent.id,
      name: "Restored garden",
      destination: path,
    })),
  );
});
