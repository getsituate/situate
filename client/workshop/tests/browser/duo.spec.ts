import { expect, test, type Page } from "./test";
import { chooseSelect } from "./select";

async function open(page: Page, query: string) {
  await page.goto(`/?workshop=controls&${query}`);
  const popup = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await popup;
  // Leave room for all poses even when the browser refuses resizeTo.
  await preview.setViewportSize({ width: 1100, height: 1000 });
  await preview.locator(".environment-content").waitFor({ state: "visible" });
  return preview;
}

test("Duo keeps the active workspace pane and draft while revealing the other panes", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "scenario=tabs-tasks-chat&profile=duo&pose=closed",
  );
  await preview.setViewportSize({ width: 1440, height: 1000 });
  const message = preview.getByRole("textbox", {
    name: "Message",
    exact: true,
  });
  const panes = preview.locator(".pane-tile");
  const task = preview.getByRole("checkbox", {
    name: "Check the new seedlings",
  });
  const canvas = preview.locator(".preview-environment");
  const fold = preview.locator(".fold");
  const key = (digit: number) =>
    preview.keyboard.press(`Control+Shift+Digit${digit}`);
  const capture = (name: string) =>
    canvas.screenshot({ path: info.outputPath(name + ".png") });
  await expect(preview.locator(".mobile-tab-trigger")).toContainText(
    "Garden weekend",
  );
  await expect(panes).toHaveCount(1);
  await message.fill("Friday morning");
  await message.evaluate((el: HTMLTextAreaElement) =>
    el.setSelectionRange(0, 6),
  );
  const strip = (await preview.locator(".pager-viewport").boundingBox())!;
  for (const button of await preview.locator(".pane-pager button").all()) {
    const box = (await button.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(strip.x);
    expect(box.x + box.width).toBeLessThanOrEqual(strip.x + strip.width + 1);
  }
  await capture("closed");
  await key(2);
  await expect(panes).toHaveCount(2);
  await expect(preview.getByRole("tab")).toHaveCount(3);
  await expect(task).toBeVisible();
  await expect(message).toBeFocused();
  await capture("open");
  await key(4);
  await expect(fold).toBeVisible();
  await expect(preview.locator(".split-handle")).toHaveCount(0);
  const hinge = (await fold.boundingBox())!;
  const left = (await panes.first().boundingBox())!;
  const right = (await panes.last().boundingBox())!;
  expect(left.x + left.width).toBeLessThanOrEqual(hinge.x + 1);
  expect(right.x).toBeGreaterThanOrEqual(hinge.x + hinge.width - 1);
  await capture("book");
  for (const digit of [8, 9, 0, 1, 2]) {
    await key(digit);
    await expect(panes).toHaveCount([1, 8, 9].includes(digit) ? 1 : 2);
    await expect(message).toBeFocused();
    expect(
      await message.evaluate((el: HTMLTextAreaElement) => [
        el.selectionStart,
        el.selectionEnd,
      ]),
    ).toEqual([0, 6]);
  }
  await preview.keyboard.type("Saturday");
  await expect(message).toHaveValue("Saturday morning");
  await task.check();
  await key(1);
  await expect(panes).toHaveCount(1);
  await expect(task).toBeChecked();
  await expect(message).toBeHidden();
  await preview.locator(".pane-pager [aria-current]").press("End");
  await expect(message).toHaveValue("Saturday morning");
  await key(2);
  await expect(task).toBeChecked();
  await preview.getByRole("tab", { name: "Files", exact: true }).click();
  await expect(panes).toHaveCount(1);
  await key(1);
  await expect(preview.locator(".mobile-tab-trigger")).toContainText("Files");
  await key(2);
  await expect(panes).toHaveCount(1);
  await preview.getByRole("tab", { name: "Garden weekend" }).click();
  await expect(message).toHaveValue("Saturday morning");
  await expect(task).toBeChecked();
});

test("Duo restores a user-created split, divider, pane history and explicit maximization", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "scenario=tabs-tasks-chat&profile=duo&pose=open",
  );
  const key = (digit: number) =>
    preview.keyboard.press(`Control+Shift+Digit${digit}`);
  const panes = preview.locator(".pane-tile");
  const divider = preview.locator(".split-handle");
  const layout = (title: string) =>
    preview.getByRole("button", { name: "Pane layout: " + title, exact: true });
  const action = (name: string) =>
    preview.getByRole("menuitem", { name, exact: true });
  await preview.getByRole("tab", { name: "Files", exact: true }).click();
  await layout("Files").click();
  await action("Add pane to the right").click();
  await preview
    .locator(".view-chooser")
    .getByRole("button", { name: "Tasks", exact: true })
    .click();
  await expect(panes).toHaveCount(2);
  await divider.press("ArrowRight");
  await expect(divider).toHaveAttribute("aria-valuenow", "55");
  await key(4);
  await expect(divider).toHaveCount(0);
  await key(1);
  await expect(panes).toHaveCount(1);
  await preview
    .getByRole("button", { name: "Back in this pane", exact: true })
    .click();
  await expect(preview.locator(".view-chooser")).toBeVisible();
  await key(2);
  await expect(divider).toHaveAttribute("aria-valuenow", "55");
  await expect(panes.first()).toHaveAttribute("aria-label", "Pane: Files");
  await panes
    .last()
    .getByRole("button", { name: "Forward in this pane", exact: true })
    .click();
  await expect(panes.last()).toHaveAttribute("aria-label", "Pane: Tasks");
  await preview
    .locator(".preview-environment")
    .screenshot({ path: info.outputPath("custom.png") });
  await layout("Tasks").click();
  await action("Maximize pane").click();
  await expect(panes).toHaveCount(1);
  await key(1);
  await expect(preview.locator(".mobile-tab-trigger")).toBeVisible();
  await key(2);
  await expect(
    preview.getByRole("tab", { name: "Files", exact: true }),
  ).toBeVisible();
  await expect(panes).toHaveCount(1);
  await preview.getByRole("button", { name: "Restore arrangement" }).click();
  await expect(divider).toHaveAttribute("aria-valuenow", "55");
});

test("Duo shows an existing three-pane tree only when it fits above the keyboard", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "scenario=tabs-overview&profile=duo&pose=book",
  );
  const panes = preview.locator(".pane-tile");
  const message = preview.getByRole("textbox", {
    name: "Message",
    exact: true,
  });
  await expect(panes).toHaveCount(3);
  await message.fill("Keep this draft");
  await preview
    .locator(".preview-environment")
    .screenshot({ path: info.outputPath("three.png") });
  const keyboard = page.getByLabel("Keyboard occlusion");
  await keyboard.check();
  await expect(panes).toHaveCount(1);
  await expect(message).toHaveValue("Keep this draft");
  await keyboard.uncheck();
  await expect(panes).toHaveCount(3);
  await expect(message).toHaveValue("Keep this draft");
  await preview.keyboard.press("Control+Shift+Digit2");
  await expect(preview.locator(".split-handle")).toHaveCount(2);
  await expect(preview.locator(".split-handle").first()).toHaveAttribute(
    "aria-valuenow",
    "56",
  );
});

test("Duo shortcuts resize a live chat without moving the caret or losing a draft", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "scenario=navigation-draft&profile=duo&keyboard=open",
  );
  const message = preview.getByRole("textbox", {
    name: "Message",
    exact: true,
  });
  const content = preview.locator(".environment-content");
  const fold = preview.locator(".fold");
  await expect(content).toHaveCSS("height", "384px");
  await expect(content).toHaveCSS("width", "382px");
  const rail = preview.locator(".duo-navigation");
  await expect(rail).toHaveAttribute("aria-hidden", "true");
  await expect(rail).toHaveCSS("pointer-events", "none");
  await expect(rail).toHaveCSS("right", "0px");
  await expect(rail).toHaveCSS("height", "384px");
  await expect(preview.locator(".duo-status")).toHaveCount(0);
  await expect(preview.locator(".duo-gesture")).toHaveCSS("bottom", "0px");
  await message.fill("First draft");
  await message.evaluate((el: HTMLTextAreaElement) =>
    el.setSelectionRange(0, 5),
  );
  for (const [key, width, height, left] of [
    [2, 867, 375, 0],
    [8, 385, 375, 84],
    [9, 385, 375, 0],
    [0, 867, 375, 0],
    [4, 867, 375, 0],
    [7, 669, 575, 0],
    [6, 594, 172, 84],
    [1, 382, 384, 0],
  ] as const) {
    await preview.keyboard.press(`Control+Shift+Digit${key}`);
    await expect(content).toHaveCSS("width", `${width}px`);
    await expect(content).toHaveCSS("height", `${height}px`);
    await expect(content).toHaveCSS("left", `${left}px`);
    if (key === 7) await expect(rail).toHaveCount(0);
    else {
      await expect(rail).toHaveCSS(left ? "left" : "right", "0px");
      await expect(rail).toHaveCSS("width", "84px");
    }
    if (key === 6) {
      const actions = (await rail.locator(".actions").boundingBox())!;
      const tabs = (await rail.locator(".tabs").boundingBox())!;
      expect(actions.y + actions.height).toBeLessThan(tabs.y);
      expect(tabs.y + tabs.height).toBeLessThanOrEqual(height);
    }
    if (key === 4) {
      await expect(fold).toHaveCSS("width", "40px");
      await expect(fold).toHaveCSS("pointer-events", "none");
      await preview
        .locator(".preview-environment")
        .screenshot({ path: info.outputPath("book.png") });
    } else if (key === 7) await expect(fold).toHaveCSS("height", "40px");
    else await expect(fold).toHaveCount(0);
    await expect(message).toBeFocused();
    await expect(message).toHaveValue("First draft");
    expect(
      await message.evaluate((el: HTMLTextAreaElement) => [
        el.selectionStart,
        el.selectionEnd,
      ]),
    ).toEqual([0, 5]);
  }
  await preview.keyboard.type("Second");
  await expect(message).toHaveValue("Second draft");
  await expect(page.getByLabel("Keyboard occlusion")).toBeChecked();
});

test("Duo keeps the active dialog between the keyboard and either outside edge", async ({
  page,
}) => {
  const preview = await open(
    page,
    "scenario=files-read&profile=duo&pose=open&split=left",
  );
  await chooseSelect(
    page.getByRole("combobox", { name: "Dialog", exact: true }),
    "name",
  );
  const field = preview.getByRole("textbox", { name: "Name", exact: true });
  await field.fill("test.md");
  await page.getByLabel("Keyboard occlusion").check();
  const dialog = preview.getByRole("dialog", { name: "New file" });
  for (const left of [84, 0]) {
    if (!left) await preview.keyboard.press("Control+Shift+Digit9");
    await expect(preview.locator(".environment-content")).toHaveCSS(
      "left",
      left + "px",
    );
    await expect(preview.locator(".environment-content")).toHaveCSS(
      "height",
      "375px",
    );
    const box = (await dialog.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(left);
    expect(box.x + box.width).toBeLessThanOrEqual(left + 385);
    expect(box.y).toBeGreaterThanOrEqual(0);
    expect(box.y + box.height).toBeLessThanOrEqual(375);
    await expect(field).toHaveValue("test.md");
  }
});

test("Duo controls share only compatible poses, keep editor content and restore ordinary profiles", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "scenario=files-source&profile=duo&pose=book&split=left",
  );
  const content = preview.locator(".environment-content");
  const pose = page.getByRole("group", { name: "Device pose" });
  const split = page.getByRole("group", { name: "Split View" });
  const source = preview.getByRole("textbox", {
    name: "Markdown source",
    exact: true,
  });
  await expect(content).toHaveCSS("left", "84px");
  await expect(preview.locator(".fold")).toHaveCSS("width", "13.5px");
  const value = (await source.inputValue()) + "\nA new paragraph.";
  await source.fill(value);
  const rail = preview.locator(".duo-navigation");
  const toggle = page.getByLabel("Show system placeholders");
  const status = preview.locator(".duo-status");
  const gesture = preview.locator(".duo-gesture");
  await expect(rail).toHaveCSS("left", "0px");
  await preview
    .locator(".preview-environment")
    .screenshot({ path: info.outputPath("split-left.png") });
  const bounds = await content.boundingBox();
  await toggle.uncheck();
  await expect(rail).toHaveCount(0);
  await expect(page).toHaveURL(/rail=off/);
  await expect(gesture).toHaveCount(0);
  expect(await content.boundingBox()).toEqual(bounds);
  await expect(source).toHaveValue(value);
  await split.getByRole("button", { name: "Right" }).click();
  await expect(content).toHaveCSS("right", "84px");
  await expect(page).toHaveURL(/split=right/);
  await expect(rail).toHaveCount(0);
  await toggle.check();
  await expect(rail).toHaveCSS("right", "0px");
  await expect(page).not.toHaveURL(/rail=off/);
  await expect(page.getByText(/Usable area: 385 × 635/)).toBeVisible();
  await page.setViewportSize({ width: 420, height: 800 });
  await page
    .locator(".environment-section")
    .screenshot({ path: info.outputPath("duo-controls.png") });
  await pose.getByRole("button", { name: "Seated" }).click();
  await expect(split).toHaveCount(0);
  await expect(content).toHaveCSS("top", "82px");
  await expect(status).toHaveCSS("height", "82px");
  await expect(gesture).toHaveCSS("height", "34px");
  await expect(page).toHaveURL(/pose=seated/);
  await expect(page).not.toHaveURL(/split=/);
  await expect(source).toHaveValue(value);
  await pose.getByRole("button", { name: "Portrait" }).click();
  await expect(preview.locator(".fold")).toHaveCount(0);
  await expect(rail).toHaveCount(0);
  await expect(content).toHaveCSS("height", "835px");
  await expect(status).toHaveCSS("pointer-events", "none");
  await expect(gesture).toHaveAttribute("aria-hidden", "true");
  await preview
    .locator(".preview-environment")
    .screenshot({ path: info.outputPath("portrait.png") });
  const portraitBounds = await content.boundingBox();
  await toggle.uncheck();
  await expect(status).toHaveCount(0);
  await expect(gesture).toHaveCount(0);
  expect(await content.boundingBox()).toEqual(portraitBounds);
  await expect(source).toHaveValue(value);
  await toggle.check();
  await expect(status).toBeVisible();
  await expect(gesture).toBeVisible();
  await preview.setViewportSize({ width: 550, height: 740 });
  await expect(page.getByText(/Usable area: 550 × 624/)).toBeVisible();
  await chooseSelect(page.getByLabel("Platform profile"), "ios");
  await expect(content).toHaveCSS("top", "59px");
  await expect(pose).toHaveCount(0);
  await expect(toggle).toHaveCount(0);
  await expect(status).toHaveCount(0);
  await expect(gesture).toHaveCount(0);
  await expect(rail).toHaveCount(0);
  await expect(page).not.toHaveURL(/pose=/);
  await chooseSelect(page.getByLabel("Platform profile"), "duo");
  await expect(content).toHaveCSS("width", "382px");
  await expect(source).toHaveValue(value);
});
