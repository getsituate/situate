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

async function review(page: Page, hasOffers: boolean) {
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({ hasOffers, first, second, attempt, requesters }) => {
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
      let confirmed = false;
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
              return confirmed
                ? { kind: "grantSent" }
                : { kind: "comparing", code: "731204" };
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
    { hasOffers, first, second, attempt, requesters },
  );
  await page.goto("/");
  await button(page, "Settings").click();
  await button(page, "Synchronization").click();
  await expect(
    page.getByText("f73f 286f a4c5 4470 9c94 4aae 1c3d 77ff", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText("c1c6 bda8 965d 4c85 8113 f11f 88ba 8707", { exact: true }),
  ).toBeVisible();
  await button(page, "Review device requests").click();
  await page
    .getByRole("textbox", { name: "Email address", exact: true })
    .fill(email);
  await button(page, "Use saved sign-in").click();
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

test("shows enrolled references before any device has requested access", async ({
  page,
}) => {
  await review(page, false);
  await expect(page.getByText("No device requests.")).toBeVisible();
  await expect(button(page, "Review request")).toHaveCount(0);
  expect(await requests(page)).toEqual([
    { action: "references", scope: garden.id },
    { action: "inbox", email, scope: garden.id, after: null },
  ]);
});

for (const matches of [true, false]) {
  test(`on the approving device, ${matches ? "matching" : "different"} codes affect only the reviewed request`, async ({
    page,
  }) => {
    await review(page, true);
    await expect(
      button(page, "Review device e00e 668c 673a, request 0b0b 0b0b"),
    ).toBeVisible();
    await button(
      page,
      "Review device 5510 668c 673a, request 0c0c 0c0c",
    ).click();
    const dialog = page.getByRole("dialog", { name: "Approve device access" });
    await expect(
      dialog.getByText(`A device is requesting access to ${garden.name}.`),
    ).toBeVisible();
    await expect(dialog.getByText("731204", { exact: true })).toBeVisible();
    expect(await requests(page)).toEqual([
      { action: "references", scope: garden.id },
      { action: "inbox", email, scope: garden.id, after: null },
      { action: "join", email, scope: garden.id, offer: second, after: null },
      { action: "poll", attempt },
    ]);
    await button(page, matches ? "Approve: codes match" : "Decline").click();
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
