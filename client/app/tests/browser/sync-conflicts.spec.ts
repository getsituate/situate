import type {
  ConflictOffer,
  ConflictComparison,
} from "../../src/synchronization/conflict-review";
import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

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
        (command: string, args: { token: string; itemId: string }) => {
          if (command === "workspace_sync_conflict_offer") return offer;
          if (
            args.token !== comparison.token ||
            args.itemId !== comparison.itemId
          )
            throw new Error("Unexpected comparison");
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
    review.getByRole("columnheader", { name: "Incoming version" }),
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
