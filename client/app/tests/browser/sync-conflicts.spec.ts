import type { Page } from "@playwright/test";
import type {
  ConflictOffer,
  ConflictComparison,
} from "../../src/synchronization/conflict-review";
import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

test("opens a disabled plugin copy from a completed sync without a source choice", async ({
  page,
}) => {
  const id = "garden-conflict-0123456789abcdef0123456789abcdef";
  await workspaceFixture(page, shellState, {
    pluginDraftFiles: {
      "1a2b3c4d-1111-4111-8111-111111111111": {
        "notes.md": "Unpublished draft",
      },
    },
    installedPlugins: [
      {
        id,
        enabled: false,
        error: null,
        manifest: {
          id,
          schemaVersion: 3,
          name: "Garden",
          description: "Plan the beds.",
          skills: [],
        },
      },
    ],
  });
  await page.addInitScript((copy) => {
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
          bindingId: "429debbc-9aba-4f82-84c6-775f8abec96a",
          phase: "quiet",
          knownPending: false,
          checkId: 1,
          lastIntegratedAt: 1700000000000,
          conflictNoticeId: "notice",
        },
        preservedFiles: [
          { kind: "plugin", name: "Garden", copy },
          {
            kind: "pluginDraft",
            name: "Garden",
            plugin: copy,
            copy: "1a2b3c4d-1111-4111-8111-111111111111",
          },
        ],
      }),
    );
  }, id);
  await page.goto("/");
  await page
    .getByRole("button", {
      name: "Synchronization: Up to date · Conflict copies saved",
    })
    .click();
  await page.getByRole("button", { name: "Garden (draft copy)" }).click();
  const draft = page.getByRole("dialog", { name: "Garden (draft copy)" });
  await draft.getByRole("button", { name: "notes.md" }).click();
  await expect(draft.getByText("Unpublished draft")).toBeVisible();
  await draft.getByRole("button", { name: "Back to files" }).click();
  await expect(draft.getByRole("button", { name: "notes.md" })).toBeVisible();
  await draft.getByRole("button", { name: "Close preview" }).click();
  await expect(draft).toBeHidden();
  await page
    .getByRole("button", { name: "Garden (conflict copy)", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Garden (conflict copy)", exact: true }),
  ).toBeVisible();
});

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
}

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
