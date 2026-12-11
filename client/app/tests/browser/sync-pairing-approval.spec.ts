import type { Page } from "@playwright/test";
import { expect, test } from "./test";
import { garden, shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const email = "tester@example.test";
const first = Array<number>(32).fill(11);
const second = Array<number>(32).fill(12);
const attempt = "74db5da0-f083-4484-ae57-d68584c7659d";
const requesters = [
  "e37c6399-70fe-4232-8b12-e00e668c673a",
  "a5e425ac-3e93-4564-8aa6-5510668c673a",
];
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function review(
  page: Page,
  hasOffers: boolean,
  busyOnFirstConfirmation = false,
) {
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({
      hasOffers,
      first,
      second,
      attempt,
      requesters,
      busyOnFirstConfirmation,
    }) => {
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
      let compared = false;
      let confirmed = false;
      let busy = busyOnFirstConfirmation;
      Reflect.set(
        window,
        "__syncPairingInvoke",
        (request: { action: string }) => {
          switch (request.action) {
            case "references":
              return {
                kind: "references",
                copy: "f73f286f-a4c5-4470-9c94-4aae1c3d77ff",
                device: "c1c6bda8-965d-4c85-8113-f11f88ba8707",
              };
            case "inbox":
              return {
                kind: "offers",
                offers: hasOffers
                  ? [
                      { attempt: first, requester: requesters[0] },
                      { attempt: second, requester: requesters[1] },
                    ]
                  : [],
                next: null,
              };
            case "join":
              return { kind: "started", attempt, request: second };
            case "poll":
              if (confirmed) return { kind: "grantSent" };
              if (compared) return { kind: "awaitingDecision" };
              compared = true;
              return { kind: "comparing", code: "731204" };
            case "confirmMatch":
              if (busy) {
                busy = false;
                return { kind: "accountBusy" };
              }
              confirmed = true;
              return { kind: "waitingForPeer" };
            case "decline":
              return { kind: "declined" };
            default:
              throw new Error("Unexpected device approval request");
          }
        },
      );
    },
    { hasOffers, first, second, attempt, requesters, busyOnFirstConfirmation },
  );
  await page.goto("/");
  if ((page.viewportSize()?.width ?? 0) <= 540)
    await button(page, "Open navigation").click();
  await button(page, "Settings").click();
  await button(page, "Synchronization").click();
  await expect(
    page.getByText("Flora Jade Iris", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText("Mira Dune Amber", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("This Mac", { exact: true })).toBeVisible();
  await expect(
    page.getByText(/f73f286f|c1c6bda8|f73f 286f|c1c6 bda8/),
  ).toHaveCount(0);
  await button(page, "Review device requests").click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Sign in").click();
  await button(page, "Continue").click();
  await expect(
    page.getByRole("dialog", { name: "Device requests" }),
  ).toBeVisible();
}

function requests(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { request: { action: string } };
      }[]
    )
      .filter(({ command }) => command === "sync_pairing")
      .map(({ args }) => args.request),
  );
}

test("shows workspace and Mac names before any device has requested access", async ({
  page,
}) => {
  await review(page, false);
  await expect(page.getByText("No device requests.")).toBeVisible();
  await expect(button(page, "Review request")).toHaveCount(0);
  expect(await requests(page)).toEqual([
    { action: "references", scope: garden.id },
    { action: "inbox", email, scope: garden.id, after: null },
  ]);
  await button(page, "Check for requests").click();
  await expect(page.getByText("No device requests.")).toBeVisible();
  expect((await requests(page)).slice(2)).toEqual([
    { action: "inbox", email, scope: garden.id, after: null },
  ]);
});

test("retains the exact comparison while a blocked confirmation awaits another click", async ({
  page,
}) => {
  await review(page, true, true);
  await button(
    page,
    "Review request from Terra Cedar Gaia: Aurora Poppy Sora",
  ).click();
  const dialog = page.getByRole("dialog", { name: "Approve device access" });
  const code = dialog.getByText("731204", { exact: true });
  await expect(code).toBeVisible();
  await button(page, "Approve: codes match").click();
  await expect(page.getByRole("alert")).toContainText(
    "Another sync action is in progress.",
  );
  await button(page, "Dismiss").click();
  await expect
    .poll(async () => (await requests(page)).slice(4))
    .toEqual([
      { action: "confirmMatch", attempt },
      { action: "poll", attempt },
    ]);
  await expect(code).toBeVisible();
  await button(page, "Approve: codes match").click();
  await expect(dialog.getByRole("status")).toContainText("Approval sent");
  expect((await requests(page)).slice(4)).toEqual([
    { action: "confirmMatch", attempt },
    { action: "poll", attempt },
    { action: "confirmMatch", attempt },
    { action: "poll", attempt },
  ]);
});

for (const matches of [true, false]) {
  test(`on the approving device, ${matches ? "matching" : "different"} codes affect only the reviewed request`, async ({
    page,
  }) => {
    if (!matches) await page.setViewportSize({ width: 540, height: 680 });
    await review(page, true);
    await expect(
      button(page, "Review request from Flora Lima Aster: Aurora Dalia Echo"),
    ).toBeVisible();
    await button(
      page,
      "Review request from Terra Cedar Gaia: Aurora Poppy Sora",
    ).click();
    const dialog = page.getByRole("dialog", { name: "Approve device access" });
    await expect(
      dialog.getByText(`A device is requesting access to ${garden.name}.`),
    ).toBeVisible();
    await expect(dialog.getByText("731204", { exact: true })).toBeVisible();
    await expect(dialog.getByRole("heading")).toBeFocused();
    expect(
      await dialog.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      ),
    ).toBe(true);
    expect(await requests(page)).toEqual([
      { action: "references", scope: garden.id },
      { action: "inbox", email, scope: garden.id, after: null },
      { action: "join", email, scope: garden.id, offer: second, after: null },
      { action: "poll", attempt },
    ]);
    if (matches) await button(page, "Approve: codes match").click();
    else {
      await button(page, "Decline").focus();
      await page.keyboard.press("Enter");
    }
    await expect(dialog.getByText("731204", { exact: true })).toHaveCount(0);
    await expect(dialog.getByRole("status")).toContainText(
      matches ? "Approval sent" : "The request was declined",
    );
    expect((await requests(page)).slice(4)).toEqual(
      matches
        ? [
            { action: "confirmMatch", attempt },
            { action: "poll", attempt },
          ]
        : [{ action: "decline", attempt }],
    );
  });
}
