import { expect, test, type Page, type TestInfo } from "./test";
import { selectScenario } from "./scenarios";
import type { TripId } from "../../src/duo-trip/model";
import type { Pose } from "../../src/workshop/platform/duo";

async function open(page: Page, scenario: TripId, pose: Pose, info: TestInfo) {
  const errors: string[] = [];
  page.context().on("weberror", (event) => errors.push(event.error().message));
  await page.goto(
    `/?workshop=controls&scenario=${scenario}&profile=duo&pose=${pose}`,
  );
  const popup = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await popup;
  await preview.setViewportSize({ width: 1100, height: 1000 });
  await preview.locator(".trip-study").waitFor();
  const first = preview.locator(".trip-study section.first");
  const second = preview.locator(".trip-study section.second");
  const button = (name: string) =>
    preview.getByRole("button", { name, exact: true });
  const key = (digit: number) =>
    preview.keyboard.press(`Control+Shift+Digit${digit}`);
  const capture = async (name: string) => {
    const area = preview.locator(".preview-environment");
    const fold = preview.locator(".fold");
    for (const panel of [first, second]) {
      if (!(await panel.isVisible())) continue;
      expect(
        await panel
          .locator(".page-body")
          .evaluate((el) => el.scrollWidth - el.clientWidth),
      ).toBeLessThanOrEqual(1);
      if (await fold.isVisible()) {
        const f = (await fold.boundingBox())!;
        const p = (await panel.boundingBox())!;
        expect(
          p.x + p.width <= f.x + 1 ||
            p.x >= f.x + f.width - 1 ||
            p.y + p.height <= f.y + 1 ||
            p.y >= f.y + f.height - 1,
        ).toBe(true);
      }
    }
    await area.screenshot({ path: info.outputPath(`${name}.png`) });
    expect(errors).toEqual([]);
  };
  return { preview, first, second, button, key, capture, errors };
}

test("follow a reference across the fold, then ask from the document", async ({
  page,
}, info) => {
  const { first, second, button, key, capture, errors } = await open(
    page,
    "duo-reference",
    "closed",
    info,
  );
  await expect(second).toBeHidden();
  await button("Studio invitation").click();
  await expect(first).toBeHidden();
  await expect(second).toContainText("Hafenweg 12");
  await key(4);
  await expect(first).toBeVisible();
  await button("Train ticket").click();
  await expect(second).toContainText("platform 6");
  await capture("reference");
  await key(1);
  await expect(first).toBeHidden();
  await button("Where’s my seat?").click();
  await expect(first).toContainText("window seat");
  await expect(second).toBeHidden();
  expect(errors).toEqual([]);
});

test("stop and resume a plan while keeping an independent reminder", async ({
  page,
}, info) => {
  const { preview, second, button, key, capture } = await open(
    page,
    "duo-work",
    "closed",
    info,
  );
  await button("Plan Friday").click();
  await key(2);
  const note = preview.getByRole("textbox", { name: "My notes" });
  await expect(note).toBeVisible();
  const noteY = (await note.boundingBox())!.y;
  await expect(second).toContainText("Train to Hamburg", { timeout: 8000 });
  await button("Stop").click();
  await note.fill("Pack a raincoat");
  await key(1);
  await expect(note).toBeFocused();
  await key(2);
  await button("Continue planning").click();
  await note.focus();
  await expect(second).toContainText("Hafenweg 12", { timeout: 12000 });
  await expect(note).toBeFocused();
  expect((await note.boundingBox())!.y).toBeCloseTo(noteY, 0);
  await button("Undo last addition").click();
  await expect(second).not.toContainText("Hafenweg 12");
  await expect(note).toHaveValue("Pack a raincoat");
  await capture("work");
});

test("review a dictated time on the table and undo the move", async ({
  page,
}, info) => {
  const { preview, first, button, key, capture } = await open(
    page,
    "duo-table",
    "seated",
    info,
  );
  await expect(first).toContainText("13:15");
  await button("Dictate a new time").click();
  await button("Cancel").click();
  await expect(first).toContainText("13:15");
  await button("Dictate a new time").click();
  await button("Stop dictation").click();
  const time = preview.getByLabel("New start time");
  await expect(time).toHaveValue("16:00");
  await time.fill("16:30");
  await capture("table");
  await key(1);
  await expect(time).toBeVisible();
  await expect(time).toHaveValue("16:30");
  await button("Move call").click();
  await expect(first).toBeVisible();
  await expect(first).toContainText("16:30");
  await key(5);
  await button("Undo move").click();
  await expect(first).toContainText("13:15");
});

test("switch to the desk, keep edits through Split View and reset both sides", async ({
  page,
}, info) => {
  const { preview, first, button, key, capture } = await open(
    page,
    "duo-reference",
    "book",
    info,
  );
  await selectScenario(page, "duo-desk");
  const task = preview.getByRole("checkbox", {
    name: "Pack both paper samples",
  });
  const note = preview.getByRole("textbox", { name: "Studio notes" });
  await task.check();
  await note.fill("Compare the covers");
  await key(8);
  await expect(first).toBeHidden();
  await expect(note).toBeFocused();
  await capture("desk-split");
  await preview.keyboard.type(" in daylight");
  await button("Tasks").click();
  await expect(task).toBeChecked();
  await key(0);
  await expect(note).toHaveValue("Compare the covers in daylight");
  await capture("desk");
  await page.getByRole("button", { name: "Reset scenario" }).click();
  await expect(task).not.toBeChecked();
  await expect(note).not.toHaveValue("Compare the covers in daylight");
});

test("drag or tap sources into a brief, then remove and revise", async ({
  page,
}, info) => {
  const { preview, second, button, key, capture } = await open(
    page,
    "duo-collect",
    "open",
    info,
  );
  await button("Train ticket Berlin → Hamburg · ICE 804").dragTo(
    preview.locator(".drop-zone"),
  );
  await expect(button("Remove Train ticket")).toBeVisible();
  await button("Hotel confirmation Hotel Linden · One night").press("Enter");
  await button("Studio invitation Design review · 13:00–14:30").click();
  await button("Remove Hotel confirmation").click();
  await preview
    .getByRole("textbox", { name: "Personal reminder" })
    .fill("Raincoat");
  await capture("collect");
  await key(1);
  await button("Make checklist").click();
  await expect(second.getByRole("checkbox")).toHaveCount(2);
  await expect(second).toContainText("Raincoat");
  await expect(second).not.toContainText("Hotel Linden");
  await button("Edit selection").click();
  await expect(button("Remove Train ticket")).toBeVisible();
});
