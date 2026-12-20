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
  blockedAction?: "join" | "confirmMatch",
) {
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({ hasOffers, first, second, attempt, requesters, blockedAction }) => {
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
      Reflect.set(
        window,
        "__syncPairingInvoke",
        (request: { action: string }) => {
          if (
            request.action === blockedAction &&
            !Reflect.get(window, "__approvalAccountReleased")
          ) {
            return { kind: "accountBusy" };
          }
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
                deviceNames: {
                  [requesters[0]]: "desk.example.test",
                  [requesters[1]]: "garden-mac.local",
                },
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
    { hasOffers, first, second, attempt, requesters, blockedAction },
  );
  await page.goto("/");
  if ((page.viewportSize()?.width ?? 0) <= 540)
    await button(page, "Open navigation").click();
  await button(page, "Settings").click();
  await button(page, "Synchronization").click();
  await expect(page.getByText("This Mac", { exact: true })).toHaveCount(0);
  await expect(
    page.getByText(/f73f286f|c1c6bda8|f73f 286f|c1c6 bda8/),
  ).toHaveCount(0);
  await button(page, "Review device requests").click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Sign in").click();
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

test("offers to review requests without displaying identity cards in settings", async ({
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
  const inbox = page.getByRole("dialog", { name: "Device requests" });
  await inbox.getByRole("button", { name: "Close", exact: true }).click();
  await expect(inbox).toBeHidden();
});

const selectedRequest = {
  action: "join",
  email,
  scope: garden.id,
  offer: second,
  after: null,
};

test("opens only the selected request when the account becomes available", async ({
  page,
}) => {
  await review(page, true, "join");
  await button(page, "Review request from garden-mac.local").click();
  const dialog = page.getByRole("dialog", { name: "Approve device access" });
  await expect(dialog.getByRole("status")).toHaveText(
    "Opening device request…",
  );
  await expect
    .poll(async () => (await requests(page)).slice(2).length)
    .toBeGreaterThan(1);
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(button(page, "Approve: codes match")).toHaveCount(0);

  await page.evaluate(() =>
    Reflect.set(window, "__approvalAccountReleased", true),
  );
  await expect(dialog.getByText("731204", { exact: true })).toBeVisible();
  const calls = (await requests(page)).slice(2);
  expect(calls.slice(0, -1)).toEqual(
    calls.slice(0, -1).map(() => selectedRequest),
  );
  expect(calls.at(-1)).toEqual({ action: "poll", attempt });
});

test("closing the request stops waiting for the account", async ({ page }) => {
  await review(page, true, "join");
  await page.clock.install();
  await button(page, "Review request from garden-mac.local").click();
  const dialog = page.getByRole("dialog", { name: "Approve device access" });
  await expect(dialog.getByRole("status")).toHaveText(
    "Opening device request…",
  );
  await button(page, "Close").click();
  await expect(dialog).toBeHidden();
  const calls = await requests(page);
  await page.evaluate(() =>
    Reflect.set(window, "__approvalAccountReleased", true),
  );
  await page.clock.fastForward(2_000);
  await expect(button(page, "Review device requests")).toBeEnabled();
  expect(await requests(page)).toEqual(calls);
});

test("finishes an explicitly confirmed comparison after temporary contention", async ({
  page,
}) => {
  await review(page, true, "confirmMatch");
  await button(page, "Review request from garden-mac.local").click();
  const dialog = page.getByRole("dialog", { name: "Approve device access" });
  const code = dialog.getByText("731204", { exact: true });
  await expect(code).toBeVisible();
  await button(page, "Approve: codes match").click();
  await expect
    .poll(async () => (await requests(page)).slice(4).length)
    .toBeGreaterThan(1);
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(code).toBeVisible();
  await page.evaluate(() =>
    Reflect.set(window, "__approvalAccountReleased", true),
  );
  await expect(dialog.getByRole("status")).toContainText("Approval sent");
  const calls = (await requests(page)).slice(4);
  expect(calls.slice(0, -1)).toEqual(
    calls.slice(0, -1).map(() => ({ action: "confirmMatch", attempt })),
  );
  expect(calls.at(-1)).toEqual({ action: "poll", attempt });
});

test("Decline stays available during approval checks and cannot undo a completed grant", async ({
  page,
}) => {
  await review(page, true);
  await button(page, "Review request from garden-mac.local").click();
  await expect(page.getByText("731204", { exact: true })).toBeVisible();
  await page.evaluate(() => {
    const pairing = Reflect.get(window, "__syncPairingInvoke");
    Reflect.set(
      window,
      "__syncPairingInvoke",
      (request: { action: string }) => {
        if (request.action !== "poll") return pairing(request);
        return new Promise((resolve) => {
          Reflect.set(window, "__finishGrant", () => resolve(pairing(request)));
        });
      },
    );
  });
  await button(page, "Approve: codes match").click();
  const dialog = page.getByRole("dialog", { name: "Approve device access" });
  const waiting = dialog.getByRole("status");
  await expect(waiting).toHaveText(
    "Waiting for confirmation on garden-mac.local.",
  );
  await expect(dialog.getByRole("heading")).toBeFocused();
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await expect(waiting.locator("svg .rest")).not.toHaveCSS(
    "animation-name",
    "none",
  );
  const decline = button(page, "Decline");
  await decline.focus();
  await page.waitForFunction(() => Reflect.has(window, "__finishGrant"));
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect(waiting.locator("svg .rest")).toHaveCSS(
    "animation-name",
    "none",
  );
  expect(await decline.isEnabled()).toBe(true);
  await expect(decline).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(decline).toBeDisabled();
  await page.evaluate(() => Reflect.get(window, "__finishGrant")());
  await expect(dialog.getByRole("status")).toContainText("Approval sent");
  await expect(dialog.locator(".situate-loading")).toHaveCount(0);
  expect((await requests(page)).slice(4)).toEqual([
    { action: "confirmMatch", attempt },
    { action: "poll", attempt },
  ]);
});

test("does not resend a comparison whose result is unknown", async ({
  page,
}) => {
  await review(page, true);
  await page.evaluate(() => {
    const pairing = Reflect.get(window, "__syncPairingInvoke");
    Reflect.set(
      window,
      "__syncPairingInvoke",
      (request: { action: string }) => {
        if (request.action === "confirmMatch") throw "syncPairing.unconfirmed";
        return pairing(request);
      },
    );
  });
  await button(page, "Review request from garden-mac.local").click();
  await expect(page.getByText("731204", { exact: true })).toBeVisible();
  await page.clock.install();
  await button(page, "Approve: codes match").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await page.clock.fastForward(2_000);
  expect((await requests(page)).slice(4)).toEqual([
    { action: "confirmMatch", attempt },
    { action: "close", attempt },
  ]);
});

for (const matches of [true, false]) {
  test(`on the approving device, ${matches ? "matching" : "different"} codes affect only the reviewed request`, async ({
    page,
  }) => {
    if (!matches) await page.setViewportSize({ width: 540, height: 680 });
    await review(page, true);
    await expect(
      button(page, "Review request from desk.example.test"),
    ).toBeVisible();
    await button(page, "Review request from garden-mac.local").click();
    const dialog = page.getByRole("dialog", { name: "Approve device access" });
    await expect(
      dialog.getByText(`A device is requesting access to ${garden.name}.`),
    ).toBeVisible();
    await expect(dialog.getByText("731204", { exact: true })).toBeVisible();
    await expect(dialog.getByRole("heading")).toBeFocused();
    await expect(dialog.locator(".situate-loading")).toHaveCount(0);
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
