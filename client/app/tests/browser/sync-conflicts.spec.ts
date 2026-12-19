import type { Page } from "@playwright/test";
import type {
  ConflictOffer,
  ConflictComparison,
} from "../../src/synchronization/conflict-review";
import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

async function openReview(
  page: Page,
  offer: ConflictOffer,
  comparison: ConflictComparison,
) {
  await page.setViewportSize({ width: 1360, height: 820 });
  await workspaceFixture(page, shellState);
  await page.addInitScript(
    ({ offer, comparison }) => {
      Reflect.set(window, "__syncPilotPreference", () => true);
      Reflect.set(window, "__syncSetupInvoke", () => ({
        kind: "status",
        status: "linked",
        transfer: null,
      }));
      Reflect.set(
        window,
        "__syncRuntimeInvoke",
        ({ scope }: { scope: string }) => ({
          scope,
          status: {
            bindingId: offer.bindingId,
            phase: "reconciliationRequired",
            checkId: 1,
            lastIntegratedAt: null,
            knownPending: true,
          },
        }),
      );
      Reflect.set(
        window,
        "__syncConflictInvoke",
        (
          command: string,
          args: { token: string; itemId: string; side?: string },
        ) => {
          if (command === "workspace_sync_conflict_offer") return offer;
          if (
            args.token !== comparison.token ||
            args.itemId !== comparison.itemId
          )
            throw new Error("Unexpected comparison");
          if (command === "workspace_sync_choose_source") {
            Reflect.set(window, "__chosenSource", args);
            throw new Error("Offer expired");
          }
          return comparison;
        },
      );
    },
    { offer, comparison },
  );
  await page.goto("/");
  await page
    .getByRole("button", {
      name: "Synchronization: Changes need review",
      exact: true,
    })
    .click();
}

test("plugin source selection is explicit and a stale choice opens the error dialog", async ({
  page,
}) => {
  const bindingId = "429debbc-9aba-4f82-84c6-775f8abec96a";
  const token = "source-review";
  const itemId = "plugin-1";
  await openReview(
    page,
    {
      bindingId,
      token,
      items: [{ id: itemId, name: "garden", kind: "plugin" }],
    },
    {
      bindingId,
      token,
      itemId,
      local: { kind: "plugin", version: null, revision: "a".repeat(40) },
      incoming: { kind: "plugin", version: null, revision: "b".repeat(40) },
      source: { changedPaths: ["SKILL.md"], changedCount: 1 },
    },
  );
  await page
    .getByRole("button", { name: "Compare versions of garden" })
    .click();
  const review = page.getByRole("dialog", { name: "garden", exact: true });
  await expect(review.getByText("SKILL.md")).toBeVisible();
  await expect(
    review.getByText(/This does not activate the plugin/),
  ).toBeVisible();
  await expect(
    review.getByRole("button", { name: "Use this device’s source" }),
  ).toBeVisible();
  const selected = () =>
    page.evaluate(() => Reflect.get(window, "__chosenSource"));
  expect(await selected()).toBeUndefined();
  await review.getByRole("button", { name: "Use the synced source" }).click();
  await expect(
    page
      .getByRole("alert")
      .filter({ hasText: "Situate could not confirm the selected source" }),
  ).toBeVisible();
  expect(await selected()).toEqual({
    scope: expect.any(String),
    itemId,
    token,
    side: "incoming",
  });
});

test("inspects staged text from synchronization settings without applying either version", async ({
  page,
}) => {
  const bindingId = "429debbc-9aba-4f82-84c6-775f8abec96a";
  const offer: ConflictOffer = {
    bindingId,
    token: "one-offer",
    items: [{ id: "file-1", name: "Garden.md", kind: "text" }],
  };
  const context = "Greenhouse\nBeds\nTools\nSeeds\nRakes\nScissors\nLadders\n";
  const comparison: ConflictComparison = {
    bindingId,
    token: offer.token,
    itemId: "file-1",
    local: {
      kind: "text",
      path: "Notes/Garden.md",
      text: context + "Water on Friday\n",
    },
    incoming: {
      kind: "text",
      path: "Notes/Garden.md",
      text: context + "Water on Sunday\n",
    },
  };
  await openReview(page, offer, comparison);
  const compare = page.getByRole("button", {
    name: "Compare versions of Garden.md",
  });
  await compare.click();
  const review = page.getByRole("dialog", { name: "Garden.md" });
  await expect(review).toBeVisible();
  await expect(
    review.getByRole("columnheader", { name: "This device" }),
  ).toBeVisible();
  await expect(
    review.getByRole("columnheader", { name: "From sync" }),
  ).toBeVisible();
  await expect(review.getByText("Water on Friday")).toBeVisible();
  await expect(review.getByText("Water on Sunday")).toBeVisible();
  await expect(review.getByText("Greenhouse")).toHaveCount(0);
  await review
    .getByRole("button", { name: "Show unchanged lines (4)" })
    .click();
  await expect(review.getByText("Greenhouse")).toHaveCount(2);
  const width = (await review.boundingBox())!.width;
  await review.getByRole("button", { name: "Enlarge comparison" }).click();
  await expect
    .poll(async () => (await review.boundingBox())!.width)
    .toBeGreaterThan(width);
  await expect(review.getByText("Greenhouse")).toHaveCount(2);
  await expect(review.getByRole("radio")).toHaveCount(0);
  await expect(review.getByRole("button", { name: "Apply" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(review).toHaveCount(0);
  await expect(compare).toBeFocused();
});
