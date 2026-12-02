import { selectScenario } from "./scenarios";
import { expect, test, type Locator, type Page } from "./test";

const reviewName = "Prepare the weekly review";
const briefName = "Prepare the morning brief";
const documentsName = "Check local documents";
const mailName = "Follow up on unanswered mail";

async function lineCount(locator: Locator) {
  return locator.evaluate((element) => {
    const range = document.createRange();
    range.selectNodeContents(element);
    return range.getClientRects().length;
  });
}

async function expectNoHorizontalOverflow(locator: Locator) {
  await expect
    .poll(() =>
      locator.evaluate((element) => element.scrollWidth <= element.clientWidth),
    )
    .toBe(true);
}

async function openActivity(page: Page, profile?: "ios" | "android") {
  await page.goto(
    `/?workshop=controls&scenario=plugins-activity${profile ? `&profile=${profile}` : ""}`,
  );
  const popup = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await popup;
  await preview.setViewportSize({ width: 1040, height: 700 });
  await expect(
    page.getByText("Preview connected", { exact: true }),
  ).toBeVisible();
  await expect(
    preview.getByRole("heading", { name: "Activity", exact: true }),
  ).toBeVisible();
  return preview;
}

test("scans the next runs by date and opens only the skipped result", async ({
  page,
}) => {
  const preview = await openActivity(page);
  const agenda = preview.getByRole("region", { name: "Next runs" });
  await expect(agenda.getByRole("heading", { level: 3 })).toHaveText([
    /Today\s+23 Nov/,
    /Tomorrow\s+24 Nov/,
    /Friday\s+27 Nov/,
  ]);
  for (const [day, name, time] of [
    ["Today", documentsName, "18:00"],
    ["Tomorrow", briefName, "08:00"],
    ["Friday", reviewName, "16:00"],
  ]) {
    const run = agenda
      .getByRole("region", { name: new RegExp(day, "i") })
      .getByRole("button", { name });
    await expect(run).toHaveAccessibleDescription(time);
    await expect(run).toHaveAttribute("aria-expanded", "false");
  }
  const skipped = preview.locator("summary").filter({ hasText: "Skipped" });
  const paused = preview.locator("summary").filter({ hasText: "Paused" });
  await expect(skipped).toHaveAccessibleName("Skipped 1");
  await expect(paused).toHaveAccessibleName("Paused 1");
  const reason = preview.getByText("The workspace was closed.", {
    exact: true,
  });
  await expect(reason).toBeHidden();
  await expect(preview.getByRole("button", { name: mailName })).toBeHidden();
  await expect(
    preview.getByText("Fridays at 16:00", { exact: false }),
  ).toBeHidden();
  await expect(
    preview.getByRole("button", { name: "Devices", exact: true }),
  ).toBeHidden();
  await skipped.focus();
  await skipped.press("Enter");
  await expect(skipped).toBeFocused();
  await expect(reason).toBeVisible();
  await expect(preview.getByText("Fri, 20 Nov at 16:00")).toBeVisible();
  await expect(preview.getByRole("button", { name: mailName })).toBeHidden();
  await expect(agenda.getByRole("button", { name: reviewName })).toBeVisible();
});

test("pauses and resumes only the selected run from its inline details", async ({
  page,
}) => {
  const preview = await openActivity(page);
  const agenda = preview.getByRole("region", { name: "Next runs" });
  const weekly = agenda.getByRole("button", { name: reviewName });
  await weekly.focus();
  await weekly.press("Enter");
  await expect(weekly).toBeFocused();
  await expect(weekly).toHaveAttribute("aria-expanded", "true");
  await expect(preview.getByRole("dialog")).toHaveCount(0);
  await expect(agenda.getByText("Fridays at 16:00 CET")).toBeVisible();
  const lastRun = agenda.getByText(/Fri, 20 Nov at 16:00/);
  await expect(lastRun).toBeHidden();
  await agenda.getByText("Run history", { exact: true }).press("Enter");
  await expect(lastRun).toBeVisible();
  await agenda.getByRole("button", { name: "Pause schedule" }).click();
  await expect(weekly).toHaveCount(0);
  await expect(agenda.getByRole("heading", { name: /Friday/ })).toHaveCount(0);
  await expect(agenda.getByRole("button", { name: briefName })).toBeVisible();
  const paused = preview
    .locator("details")
    .filter({ has: preview.locator("summary").filter({ hasText: "Paused" }) });
  await expect(paused.locator("summary")).toHaveAccessibleName("Paused 2");
  const pausedWeekly = paused.getByRole("button", { name: reviewName });
  await expect(pausedWeekly).toBeFocused();
  await pausedWeekly.press("Enter");
  await paused.getByRole("button", { name: "Resume schedule" }).click();
  await expect(weekly).toBeFocused();
  await expect(weekly).toHaveAccessibleDescription("16:00");
  await expect(weekly).toHaveAttribute("aria-expanded", "false");
  await expect(paused.getByRole("button", { name: mailName })).toBeVisible();
  await expect(paused.locator("summary")).toHaveAccessibleName("Paused 1");

  await paused.getByRole("button", { name: mailName }).click();
  await paused.getByRole("button", { name: "Resume schedule" }).click();
  const tomorrow = agenda.getByRole("region", { name: /Tomorrow/ });
  await expect(tomorrow.getByRole("button")).toHaveText([
    /Prepare the morning brief.*08:00/s,
    /Follow up on unanswered mail.*10:00/s,
  ]);
  await expect(tomorrow.getByRole("button", { name: mailName })).toBeFocused();
  await expect(paused).toHaveCount(0);

  await preview.getByRole("tab", { name: "Files", exact: true }).click();
  await expect(weekly).toHaveCount(0);
  await preview.getByRole("tab", { name: "Activity", exact: true }).click();
  await expect(weekly).toBeVisible();
});

test("sets one or several devices inline and discards unsaved changes", async ({
  page,
}) => {
  const preview = await openActivity(page);
  await preview.setViewportSize({ width: 390, height: 700 });
  await preview.getByRole("button", { name: documentsName }).click();
  const devices = preview.getByRole("button", { name: "Devices", exact: true });
  await devices.click();
  const editor = preview.getByRole("group", { name: "Devices", exact: true });
  await expect(editor).toBeFocused();
  const help = preview.getByRole("button", {
    name: "How devices run this schedule",
  });
  const helpDetails = preview.getByRole("dialog", {
    name: "How devices run this schedule",
  });
  await expect(helpDetails).toBeHidden();
  await help.press("Enter");
  await expect(helpDetails).toContainText("Runs on each selected device");
  await expect(helpDetails).toBeVisible();
  await preview.keyboard.press("Escape");
  await expect(helpDetails).toBeHidden();
  await expect(help).toBeFocused();
  const studio = editor.getByRole("checkbox", { name: /Studio Mac/ });
  const laptop = editor.getByRole("checkbox", { name: "MacBook Air" });
  await expect(studio).toBeChecked();
  await expect(laptop).toBeChecked();
  await studio.uncheck();
  await laptop.uncheck();
  const save = editor.getByRole("button", { name: "Save", exact: true });
  await expect(save).toBeDisabled();
  await expectNoHorizontalOverflow(preview.locator(".activity-view"));
  await editor
    .getByRole("button", { name: "Cancel", exact: true })
    .press("Escape");
  await expect(devices).toBeFocused();
  await devices.click();
  await expect(studio).toBeChecked();
  await expect(laptop).toBeChecked();
  await laptop.uncheck();
  await preview.getByRole("button", { name: briefName }).click();
  await preview.getByRole("button", { name: documentsName }).click();
  await expect(editor).toBeHidden();
  await devices.click();
  await expect(laptop).toBeChecked();
  await laptop.uncheck();
  await save.click();
  await expect(devices).toBeFocused();
  await expect(
    preview.getByText("Devices updated.", { exact: true }),
  ).toBeVisible();
  await devices.click();
  await expect(studio).toBeChecked();
  await expect(laptop).not.toBeChecked();
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();

  await preview.locator("summary").filter({ hasText: "Paused" }).click();
  await preview.getByRole("button", { name: mailName }).click();
  await devices.click();
  await expect(helpDetails).toBeHidden();
  const mailLaptop = editor.getByRole("radio", { name: "MacBook Air" });
  const mailStudio = editor.getByRole("radio", { name: /Studio Mac/ });
  await mailLaptop.check();
  await expect(mailStudio).not.toBeChecked();
  await save.click();
  await devices.click();
  await expect(mailLaptop).toBeChecked();
  await expect(mailStudio).not.toBeChecked();
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  const result = preview.getByText("No email was sent.", { exact: false });
  await expect(result).toBeHidden();
  await preview.getByText("Run history", { exact: true }).click();
  await expect(result).toBeVisible();
});

test("keeps dates, runs and exceptions on one reading column", async ({
  page,
}, info) => {
  const preview = await openActivity(page);
  await preview.setViewportSize({ width: 1440, height: 860 });
  const view = preview.locator(".activity-view");
  const time = preview.getByText("08:00", { exact: true });
  const date = preview.getByText("24 Nov", { exact: true });
  const next = preview.getByRole("heading", { name: /Today/ });
  const skipped = preview.locator("summary").filter({ hasText: "Skipped" });
  const firstRow = preview.getByRole("button", { name: documentsName });
  const heading = preview.getByRole("heading", {
    name: "Activity",
    exact: true,
  });
  async function expectAligned() {
    const day = (await next.boundingBox())!;
    const row = (await firstRow.boundingBox())!;
    const review = (await skipped.boundingBox())!;
    const title = (await heading.boundingBox())!;
    expect(Math.abs(title.x - day.x)).toBeLessThan(1);
    expect(Math.abs(day.x - row.x)).toBeLessThan(1);
    expect(Math.abs(row.x - review.x)).toBeLessThan(1);
    expect(review.y).toBeGreaterThan((await time.boundingBox())!.y);
  }
  await expectAligned();
  const calendar = view.locator("header img");
  await expect(calendar).toBeVisible();
  await expect(calendar).toHaveAttribute("alt", "");
  await preview.screenshot({
    path: info.outputPath("activity-wide.png"),
    animations: "disabled",
  });
  for (const width of [1040, 768, 690, 600, 390, 320]) {
    await preview.setViewportSize({ width, height: 760 });
    expect(await lineCount(time)).toBe(1);
    expect(await lineCount(date)).toBe(1);
    await expectAligned();
    await expectNoHorizontalOverflow(view);
  }
  await preview.screenshot({
    path: info.outputPath("activity-narrow.png"),
    animations: "disabled",
  });
  await skipped.click();
  await expect(
    preview.getByText("The workspace was closed.", { exact: true }),
  ).toBeVisible();
  await expectNoHorizontalOverflow(view);

  await preview.setViewportSize({ width: 320, height: 760 });
  await preview.evaluate(() => {
    document.documentElement.style.fontSize = "200%";
  });
  await expect(calendar).toBeHidden();
  await expect(heading).toBeVisible();
  await expectNoHorizontalOverflow(view);

  await preview.evaluate(() => {
    document.documentElement.style.fontSize = "";
  });
  await preview.setViewportSize({ width: 1440, height: 860 });
  await preview
    .getByRole("button", { name: "Pane layout: Activity", exact: true })
    .click();
  await preview
    .getByRole("menu", { name: "Pane layout", exact: true })
    .getByRole("menuitem", { name: "Add pane to the right", exact: true })
    .click();
  await expect(
    preview.getByRole("heading", {
      name: "What would you like here?",
      exact: true,
    }),
  ).toBeVisible();
  expect((await view.boundingBox())!.width).toBeLessThan(750);
  await expectAligned();
  await expectNoHorizontalOverflow(view);
  await preview.screenshot({
    path: info.outputPath("activity-split.png"),
    animations: "disabled",
  });
});

for (const [profile, width] of [
  ["ios", 390],
  ["android", 412],
] as const) {
  test(`keeps the device editor usable when the ${profile} profile narrows`, async ({
    page,
  }, info) => {
    const preview = await openActivity(page, profile);
    await preview.setViewportSize({ width, height: 844 });
    const view = preview.locator(".activity-view");
    const row = preview.getByRole("button", { name: documentsName });
    const time = row.locator("time");
    const title = row.getByText(documentsName);
    expect((await time.boundingBox())!.x).toBeGreaterThan(
      (await title.boundingBox())!.x,
    );
    await row.click();
    await preview.getByRole("button", { name: "Devices", exact: true }).click();
    const editor = preview.getByRole("group", { name: "Devices", exact: true });
    const laptop = editor.getByRole("checkbox", { name: "MacBook Air" });
    await laptop.uncheck();
    await preview.screenshot({
      path: info.outputPath(`activity-devices-${profile}.png`),
    });
    await preview.setViewportSize({ width: 320, height: 640 });
    expect((await time.boundingBox())!.y).toBeGreaterThan(
      (await title.boundingBox())!.y,
    );
    await expect(laptop).not.toBeChecked();
    await expect(
      editor.getByRole("button", { name: "Save", exact: true }),
    ).toBeEnabled();
    await editor
      .locator(".agenda-device-name")
      .last()
      .evaluate((element) => {
        element.textContent =
          "MacBook für Dokumente und Erinnerungen im Homeoffice";
      });
    await preview.evaluate(() => {
      document.documentElement.dir = "rtl";
      document.documentElement.style.fontSize = "200%";
    });
    await expectNoHorizontalOverflow(view);
    await expect(
      editor.getByRole("button", { name: "Save", exact: true }),
    ).toBeVisible();
    await editor.getByRole("button", { name: "Save", exact: true }).click();
    await expect(
      preview.getByRole("button", { name: "Devices", exact: true }),
    ).toBeFocused();
  });
}

test("shows a paged run history without clipping the next action", async ({
  page,
}, info) => {
  const preview = await openActivity(page, "ios");
  await preview.setViewportSize({ width: 390, height: 844 });
  await preview.getByRole("button", { name: briefName }).click();
  const history = preview.locator(".agenda-history");
  const toggle = history.locator("summary");
  await toggle.click();
  await expect(history.getByRole("listitem")).toHaveCount(20);
  await preview.screenshot({
    path: info.outputPath("activity-history-ios.png"),
  });
  const older = history.getByRole("button", {
    name: "Load older runs",
    exact: true,
  });
  await older.press("Enter");
  await expect(history.getByRole("listitem")).toHaveCount(24);
  await expect(history.getByRole("listitem").nth(20)).toBeFocused();
  await expect(older).toHaveCount(0);
  await expectNoHorizontalOverflow(preview.locator(".activity-view"));
  await toggle.click();
  await expect(history.getByRole("listitem")).toHaveCount(0);
  await toggle.click();
  await expect(history.getByRole("listitem")).toHaveCount(20);
});

test("opens Activity through All views and lets the user pin it", async ({
  page,
}) => {
  const preview = await openActivity(page);
  const agenda = preview.getByRole("region", { name: "Activity", exact: true });
  await expect(
    preview.getByRole("tab", { name: "Activity", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(agenda).not.toContainText("Field notes");
  await expect(
    preview.getByRole("button", { name: "Back to plugins" }),
  ).toHaveCount(0);
  await preview.getByRole("button", { name: "New tab", exact: true }).click();
  const chooser = preview.locator(".view-chooser");
  await expect(
    chooser.getByRole("button", { name: "Activity", exact: true }),
  ).toHaveCount(0);
  await chooser.getByRole("button", { name: "All views", exact: true }).click();
  await chooser
    .getByRole("button", { name: "Pin Activity", exact: true })
    .click();
  await expect(
    chooser.getByRole("button", { name: "Unpin Activity", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await chooser.getByRole("button", { name: "Activity", exact: true }).click();
  await expect(agenda.getByRole("heading", { name: /Today/ })).toBeVisible();
  await preview.getByRole("button", { name: documentsName }).click();
  const more = preview.getByRole("button", { name: "About this schedule" });
  const description = preview.getByRole("dialog", {
    name: "About this schedule",
  });
  await expect(description).toBeHidden();
  await more.click();
  await expect(description).toContainText("Look for new PDFs");
  await expect(description).toBeVisible();
});

test("uses an empty starting state without showing stale schedule groups", async ({
  page,
}, info) => {
  const preview = await openActivity(page);
  await selectScenario(page, "plugins-activity-empty");
  await expect(
    preview.getByRole("heading", { name: "No schedules yet" }),
  ).toBeVisible();
  await expect(preview.getByRole("region", { name: "Next runs" })).toHaveCount(
    0,
  );
  await expect(
    preview.locator("summary").filter({ hasText: /Skipped|Paused/ }),
  ).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("activity-empty.png"),
    animations: "disabled",
  });
});
