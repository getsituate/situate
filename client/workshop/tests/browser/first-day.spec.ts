import { expect, test, type Page } from "./test";
import { selectOption, selectOptions } from "./select";
import copy from "../../src/localization/en.first-day.json" with { type: "json" };
import steps from "../../src/localization/en.first-steps.json" with { type: "json" };

async function open(
  page: Page,
  scenario: string,
  width: number,
  reducedMotion: "reduce" | "no-preference" = "reduce",
) {
  await page.goto(`/?workshop=controls&scenario=${scenario}&profile=mac`);
  const popup = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await popup;
  await preview.setViewportSize({ width, height: width > 800 ? 860 : 630 });
  await preview.emulateMedia({ reducedMotion });
  return preview;
}
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const draft = (page: Page) =>
  page
    .locator("[data-first-day-pane]")
    .getByRole("textbox", { name: "Message", exact: true });
const suggestions = (page: Page) =>
  page.getByRole("region", { name: steps.heading });
async function newConversation(page: Page) {
  const add = page
    .locator(".conversations")
    .getByRole("button", { name: "New conversation", exact: true });
  if (!(await add.isVisible()))
    await page.getByRole("button", { name: /^Workspace navigation:/ }).click();
  await add.click();
}

test("lists Welcome and the four setup steps with direct entry to model verification and plugins", async ({
  page,
}) => {
  const preview = await open(page, "first-entry-create", 1280);
  await page.locator(".scenario-filters summary").click();
  await page
    .getByRole("group", { name: "Scenario topics" })
    .getByRole("button", { name: /^Onboarding\b/ })
    .click();
  const scenarios = page.getByRole("combobox", {
    name: "Scenario",
    exact: true,
  });
  expect((await selectOptions(scenarios)).map(({ label }) => label)).toEqual([
    "Welcome",
    "1 · Create a workspace",
    "2 · Connect AI",
    "3 · How Situate works",
    "4 · About you",
  ]);
  const starting = page.getByRole("combobox", {
    name: "Starting state",
    exact: true,
  });
  await selectOption(scenarios, "first-entry-ai");
  expect((await selectOptions(starting)).map(({ label }) => label)).toEqual([
    "Choose a provider",
    "Verify a model",
  ]);
  await selectOption(starting, "first-entry-model");
  await expect(
    preview.getByLabel("Model for setup", { exact: true }),
  ).toBeVisible();
  await selectOption(scenarios, "first-day-explanation");
  await selectOption(starting, "first-day-plugins");
  await expect(
    preview.getByRole("heading", { name: copy.pluginHeading }),
  ).toBeVisible();
  await selectOption(scenarios, "first-day-context");
  await expect(starting).toHaveCount(0);
  await expect(
    preview.getByRole("heading", { name: copy.contextTitle }),
  ).toBeVisible();
});

test("leads from Welcome through the explanation to the first steps in chat", async ({
  page,
}, info) => {
  const preview = await open(page, "first-entry", 1280, "no-preference");
  const errors: string[] = [];
  preview.on("pageerror", (error) => errors.push(error.message));
  const explanation = preview.getByRole("heading", {
    name: copy.explanationHeading,
  });
  const purpose = preview.getByRole("textbox", { name: copy.contextLabel });
  const progress = preview.getByRole("navigation", { name: "Workspace setup" });
  const activeStep = progress.locator('[aria-current="step"]');
  await expect(preview.locator(".fullscreen-welcome")).toBeVisible();
  await preview.getByRole("button", { name: /Skip/i }).click();
  await preview.emulateMedia({ reducedMotion: "reduce" });
  await expect(progress.getByRole("listitem")).toHaveCount(4);
  await expect(activeStep).toContainText(copy.steps[0]!);
  await preview
    .getByRole("textbox", { name: "Workspace name", exact: true })
    .fill("Workshop notebook");
  await button(preview, "Create workspace").click();
  await expect(
    preview.getByRole("heading", { name: "Choose a provider", exact: true }),
  ).toBeVisible();
  await expect(activeStep).toContainText(copy.steps[1]!);
  await expect(button(preview, "Finish later")).toHaveCount(0);
  await expect(explanation).toHaveCount(0);
  await expect(purpose).toHaveCount(0);
  await preview.getByRole("button", { name: /^OpenRouter\b/ }).click();
  await preview.getByRole("button", { name: /^API key or token\b/ }).click();
  await preview.getByLabel(/^API key or token\b/).fill("example-key-not-valid");
  await button(preview, "Connect").click();
  await selectOption(
    preview.getByLabel("Model for setup", { exact: true }),
    "example-router",
  );
  await button(preview, "Check model and begin").click();
  await expect(explanation).toBeFocused();
  await expect(activeStep).toContainText(copy.steps[2]!);
  await expect(purpose).toHaveCount(0);
  const slide = preview.getByRole("img", { name: copy.draftAlt });
  await expect(slide).toBeVisible();
  await expect
    .poll(() => slide.evaluate((image: HTMLImageElement) => image.naturalWidth))
    .toBeGreaterThan(0);
  await preview.screenshot({ path: info.outputPath("explanation-draft.png") });
  const request = button(preview, copy.requestFrame);
  await request.focus();
  await request.press("Enter");
  await expect(request).toHaveAttribute("aria-pressed", "true");
  await expect(
    preview.getByRole("img", { name: copy.requestAlt }),
  ).toBeVisible();
  await expect(preview.getByText(copy.requestCaption)).toBeVisible();
  const plugins = preview.getByRole("heading", { name: copy.pluginHeading });
  await button(preview, copy.next).click();
  await expect(plugins).toBeFocused();
  await expect(activeStep).toContainText(copy.steps[2]!);
  await expect(purpose).toHaveCount(0);
  const pluginImage = preview.getByRole("img", { name: copy.pluginAlt });
  await expect
    .poll(() =>
      pluginImage.evaluate((image: HTMLImageElement) => image.naturalWidth),
    )
    .toBeGreaterThan(0);
  await preview.screenshot({
    path: info.outputPath("explanation-plugins.png"),
  });
  await button(preview, copy.back).click();
  await expect(explanation).toBeFocused();
  await expect(request).toHaveAttribute("aria-pressed", "true");
  await button(preview, copy.next).click();
  await button(preview, copy.next).click();
  await expect(activeStep).toContainText(copy.steps[3]!);
  await purpose.fill(copy.contextPlaceholder);
  await button(preview, copy.back).click();
  await expect(plugins).toBeFocused();
  await button(preview, copy.next).click();
  await expect(purpose).toHaveValue(copy.contextPlaceholder);
  await preview.screenshot({ path: info.outputPath("workspace-purpose.png") });
  await button(preview, copy.open).click();
  await expect(progress).toHaveCount(0);
  await expect(
    preview.getByRole("heading", { name: steps.heading }),
  ).toBeFocused();
  await expect(draft(preview)).toHaveValue("");
  await expect(
    suggestions(preview)
      .getByRole("region", { name: steps.groups.explore })
      .getByRole("listitem"),
  ).toHaveCount(2);
  await expect(
    suggestions(preview)
      .getByRole("region", { name: steps.groups.content })
      .getByRole("listitem"),
  ).toHaveCount(3);
  await expect
    .poll(() =>
      suggestions(preview)
        .locator(".bend")
        .evaluate((image: HTMLImageElement) => image.naturalWidth),
    )
    .toBeGreaterThan(0);
  await preview.screenshot({ path: info.outputPath("first-steps.png") });
  expect(errors).toEqual([]);
});

test("the explanation is readable in a narrow window and does not require opening the request image", async ({
  page,
}, info) => {
  const preview = await open(page, "first-day-explanation", 520);
  await expect(
    preview.getByRole("heading", { name: copy.explanationHeading }),
  ).toBeVisible();
  const frame = preview.getByRole("img", { name: copy.draftAlt });
  await expect
    .poll(() => frame.evaluate((image: HTMLImageElement) => image.naturalWidth))
    .toBeGreaterThan(0);
  expect(
    await preview
      .locator(".setup-frame")
      .evaluate((root) => root.scrollWidth <= root.clientWidth),
  ).toBe(true);
  await frame.scrollIntoViewIfNeeded();
  await preview.screenshot({ path: info.outputPath("explanation-narrow.png") });
  await button(preview, copy.next).click();
  await expect(
    preview.getByRole("heading", { name: copy.pluginHeading }),
  ).toBeVisible();
  const pluginImage = preview.getByRole("img", { name: copy.pluginAlt });
  await pluginImage.scrollIntoViewIfNeeded();
  await expect(pluginImage).toBeInViewport();
  expect(
    await preview
      .locator(".setup-frame")
      .evaluate((root) => root.scrollWidth <= root.clientWidth),
  ).toBe(true);
  await preview.screenshot({ path: info.outputPath("plugins-narrow.png") });
  await button(preview, copy.next).click();
  await expect(
    preview.getByRole("textbox", { name: copy.contextLabel }),
  ).toBeVisible();
});

test("can dismiss the first steps in a narrow workspace without losing a draft", async ({
  page,
}, info) => {
  const preview = await open(page, "first-day-context", 520);
  const brief = preview.getByRole("textbox", { name: copy.contextLabel });
  await expect(brief).toBeVisible();
  await expect(
    preview.getByRole("button", {
      name: "Open import conversation",
      exact: true,
    }),
  ).toHaveCount(0);
  await expect(button(preview, "Finish later")).toHaveCount(0);
  await expect(button(preview, "Skip for now")).toHaveCount(0);
  await expect(button(preview, copy.open)).toBeInViewport();
  await preview.screenshot({
    path: info.outputPath("workspace-purpose-narrow.png"),
  });
  await expect(brief).toHaveValue("");
  await button(preview, copy.open).click();
  await expect(suggestions(preview).getByRole("listitem")).toHaveCount(5);
  await expect(draft(preview)).toBeInViewport({ ratio: 1 });
  await preview.screenshot({ path: info.outputPath("first-steps-narrow.png") });
  await preview.setViewportSize({ width: 360, height: 640 });
  expect(
    await suggestions(preview).evaluate(
      (panel) => panel.scrollWidth <= panel.clientWidth,
    ),
  ).toBe(true);
  const last = button(preview, steps.items.notes.label);
  await last.focus();
  await expect(last).toBeInViewport();
  await preview.screenshot({
    path: info.outputPath("first-steps-stacked.png"),
  });
  await draft(preview).fill("I already have something to ask.");
  await button(preview, steps.hide).click();
  await expect(suggestions(preview)).toHaveCount(0);
  await expect(preview.locator(".empty-chat .greeting")).toBeVisible();
  await expect(draft(preview)).toBeFocused();
  await expect(draft(preview)).toHaveValue("I already have something to ask.");
  await newConversation(preview);
  await expect(suggestions(preview)).toHaveCount(0);
  await expect(draft(preview)).toHaveValue("");
  await preview.reload();
  await expect(preview.locator(".empty-chat .greeting")).toBeVisible();
  await expect(suggestions(preview)).toHaveCount(0);
});

test("restores unused first steps from Appearance settings", async ({
  page,
}, info) => {
  const preview = await open(page, "first-day-context", 1280);
  await button(preview, copy.open).click();
  await button(preview, steps.items.week.label).click();
  await newConversation(preview);
  await button(preview, steps.hide).click();
  await expect(suggestions(preview)).toHaveCount(0);
  await button(preview, "Settings").click();
  await button(preview, "Appearance").click();
  const toggle = preview.getByRole("switch", {
    name: steps.settingLabel,
    exact: true,
  });
  await expect(toggle).not.toBeChecked();
  await toggle.check();
  await expect(toggle).toBeChecked();
  await preview.screenshot({
    path: info.outputPath("first-steps-setting.png"),
  });
  await newConversation(preview);
  await expect(suggestions(preview).getByRole("listitem")).toHaveCount(4);
  await expect(
    suggestions(preview).getByRole("button", {
      name: steps.items.week.label,
      exact: true,
    }),
  ).toHaveCount(0);
});

test("opens each suggestion as an unsent draft and falls back to the regular greeting after all five", async ({
  page,
}, info) => {
  const preview = await open(page, "first-day-context", 1280);
  await button(preview, copy.open).click();
  const entries = Object.values(steps.items);
  for (const [index, item] of entries.entries()) {
    await expect(suggestions(preview).getByRole("listitem")).toHaveCount(
      entries.length - index,
    );
    const choice = suggestions(preview).getByRole("button", {
      name: item.label,
      exact: true,
    });
    if (item === steps.items.week) {
      await expect(
        suggestions(preview).getByRole("region", {
          name: steps.groups.content,
        }),
      ).toHaveCount(0);
      await choice.focus();
      await choice.press("Enter");
    } else await choice.click();
    await expect(suggestions(preview)).toHaveCount(0);
    await expect(draft(preview)).toBeFocused();
    await expect(draft(preview)).toHaveValue(item.prompt);
    await expect(preview.locator(".chat-message.user")).toHaveCount(0);
    if (index === 0) {
      await draft(preview).fill("Which plugin would help me prepare classes?");
      await preview.screenshot({
        path: info.outputPath("suggestion-draft.png"),
      });
    }
    await newConversation(preview);
    await expect(draft(preview)).toHaveValue("");
  }
  await expect(suggestions(preview)).toHaveCount(0);
  await expect(preview.locator(".empty-chat .greeting")).toBeVisible();
  await preview
    .locator(".conversations")
    .getByRole("button", { name: new RegExp(`^${steps.items.plugins.label}`) })
    .click();
  await expect(draft(preview)).toHaveValue(
    "Which plugin would help me prepare classes?",
  );
});
