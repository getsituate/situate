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

const laptop = "c1c6bda8-965d-4c85-8113-f11f88ba8707";
const desktop = "672f00b5-48a8-4578-9395-111a88ba8707";
const pairingAttempt = "5b45522c-0dd8-4951-9799-5401489c9525";

async function start(
  page: Page,
  pilot = true,
  available = true,
  pairing = false,
) {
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
    ({
      owner,
      copy,
      other,
      pilot,
      available,
      pairing,
      pairingAttempt,
      desktop,
      laptop,
    }) => {
      Reflect.set(window, "__syncPilotPreference", () => pilot);
      Reflect.set(window, "__syncAccountInvoke", () => ({
        kind: "session",
        hasSavedSession: true,
      }));
      let confirmed = false;
      Reflect.set(
        window,
        "__syncPairingInvoke",
        (request: { action: string }) => {
          switch (request.action) {
            case "start":
              return {
                kind: "started",
                attempt: pairingAttempt,
                request: Array<number>(32).fill(12),
              };
            case "poll":
              return confirmed
                ? { kind: "admitted" }
                : { kind: "comparing", code: "731204" };
            case "confirmMatch":
              confirmed = true;
              return { kind: "waitingForPeer" };
            default:
              throw new Error("Unexpected sync pairing request");
          }
        },
      );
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
                approvingDevices: {},
                next: null,
                ...(pairing
                  ? {
                      approvingDevices: { [copy]: [desktop, laptop] },
                    }
                  : {}),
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
    {
      owner,
      copy,
      other,
      pilot,
      available,
      pairing,
      pairingAttempt,
      desktop,
      laptop,
    },
  );
  await page.goto("/");
}

async function requests(page: Page, ipc = "sync_restore") {
  return page.evaluate(
    (ipc) =>
      (
        Reflect.get(window, "__ipcCalls") as {
          command: string;
          args: { request: { action: string } };
        }[]
      )
        .filter(({ command }) => command === ipc)
        .map(({ args }) => args.request),
    ipc,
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
    page.getByRole("listitem").getByText(/^[0-9a-f]{4} [0-9a-f]{4}$/u),
  ).toHaveText(["5ca3 c27b", "1c3d 77ff"]);
  await button(page, "Select workspace 1c3d 77ff").click();
  await expect(button(page, "Approve on another device")).toHaveCount(0);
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

test("pairs only the explicitly selected copy and device before offering a download", async ({
  page,
}) => {
  await start(page, true, true, true);
  await button(page, /^Bring a workspace from sync/).click();
  await page.getByLabel("Email address").fill(email);
  await button(page, "Use saved sign-in").click();
  await button(page, "Continue").click();
  await button(page, "Select workspace 5ca3 c27b").click();
  await expect(button(page, "Approve on another device")).toHaveCount(0);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await button(page, "Select workspace 1c3d 77ff").click();
  await expect(button(page, "Approve on another device")).toBeDisabled();
  await page
    .getByRole("combobox", { name: "Approving device reference" })
    .click();
  await expect(
    page.getByRole("option", { name: "111a 88ba 8707" }),
  ).toBeVisible();
  await page.getByRole("option", { name: "f11f 88ba 8707" }).click();
  await expect(
    page.getByText("c1c6 bda8 965d 4c85 8113 f11f 88ba 8707", { exact: true }),
  ).toBeVisible();
  await button(page, "Approve on another device").click();
  await expect(page.getByText("731204", { exact: true })).toBeVisible();
  expect(await requests(page, "sync_pairing")).toEqual([
    { action: "start", email, selected: { ...owner, copy }, approver: laptop },
    { action: "poll", attempt: pairingAttempt },
  ]);
  await expect(button(page, "Download and open")).toHaveCount(0);
  await button(page, "Codes match").click();
  await expect(page.getByText("731204", { exact: true })).toHaveCount(0);
  await expect(button(page, "Download and open")).toBeEnabled();
  expect((await requests(page, "sync_pairing")).slice(2)).toEqual([
    { action: "confirmMatch", attempt: pairingAttempt },
    { action: "poll", attempt: pairingAttempt },
  ]);
  expect((await requests(page)).map(({ action }) => action)).toEqual([
    "availability",
    "catalog",
  ]);
});
