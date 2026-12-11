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
async function showMore(preview: Page) {
  await suggestions(preview).getByRole("button", { name: steps.more }).click();
}

async function newConversation(page: Page) {
  const add = page
    .locator(".conversations")
    .getByRole("button", { name: "New conversation", exact: true });
  if (!(await add.isVisible()))
    await page.getByRole("button", { name: /^Workspace navigation:/ }).click();
  await add.click();
}

async function openWorkingMethod(preview: Page) {
  const method = steps.workingMethod;
  await suggestions(preview)
    .getByRole("button", { name: method.label })
    .click();
  await button(preview, method.introAction).click();
  await button(preview, "Files").click();
  await button(preview, "working-method.md").click();
}

test("guides the first rule through Files and hands off to an editable unsent chat", async ({
  page,
}, info) => {
  const method = steps.workingMethod;
  const preview = await open(page, "first-day-working-method", 1280);
  await draft(preview).fill("An unrelated draft");
  await preview.screenshot({ path: info.outputPath("first-steps-entry.png") });
  await suggestions(preview)
    .getByRole("button", { name: method.label })
    .click();
  const intro = preview.getByRole("region", { name: method.introTitle });
  await expect(intro).toContainText(method.introHint);
  await expect(intro.getByRole("heading")).toBeFocused();
  await expect(intro).toContainText("1 of 4");
  await expect(preview.locator(".guide-cue")).toHaveCount(0);
  await preview.screenshot({ path: info.outputPath("guide-intro.png") });
  await preview.keyboard.press("Shift+Tab");
  await expect(button(preview, method.introAction)).toBeFocused();
  await preview.keyboard.press("Enter");
  const filesGuide = preview.getByRole("region", { name: method.filesTitle });
  await expect(filesGuide).toContainText("2 of 4");
  await expect(preview.locator(".guide-cue")).toHaveCSS(
    "animation-name",
    "none",
  );
  const files = button(preview, "Files");
  await expect(files).toBeFocused();
  await expect(files).toHaveAccessibleDescription(method.filesHint);
  await preview.keyboard.press("Tab");
  await expect(button(preview, method.close)).toBeFocused();
  await preview.keyboard.press("Tab");
  await expect(files).toBeFocused();
  await preview.screenshot({ path: info.outputPath("guide-files.png") });
  await files.press("Enter");
  await expect(
    preview.getByRole("searchbox", { name: "Filter files by name" }),
  ).toHaveValue("working-method.md");
  const file = button(preview, "working-method.md");
  await expect(file).toBeFocused();
  await preview.screenshot({ path: info.outputPath("guide-find.png") });
  await file.press("Enter");
  await expect(
    preview.getByRole("heading", { name: method.documentTitle }),
  ).toBeFocused();
  const guide = preview.locator(".guide-overlay").getByRole("region", {
    name: method.documentTitle,
  });
  await expect(guide).toContainText(method.documentHint);
  await preview.screenshot({ path: info.outputPath("guide-document.png") });
  await guide.getByRole("button", { name: method.draftButton }).click();
  await expect(guide).toHaveCount(0);
  await expect(draft(preview)).toBeFocused();
  await expect(draft(preview)).toHaveValue(method.prompt);
  await expect(preview.locator(".chat-message.user")).toHaveCount(0);
  await draft(preview).fill("Help me keep ideas in the right place.");
  await expect(draft(preview)).toHaveValue(
    "Help me keep ideas in the right place.",
  );
  await button(preview, "Files").click();
  const filter = preview.getByRole("searchbox", {
    name: "Filter files by name",
  });
  await filter.fill("working-method.md");
  await file.click();
  await expect(
    preview.getByRole("heading", { name: "working-method.md" }),
  ).toBeVisible();
  await expect(guide).toHaveCount(0);
});

test("stray clicks leave the guide and the controls behind it unchanged", async ({
  page,
}, info) => {
  const method = steps.workingMethod;
  const preview = await open(
    page,
    "first-day-working-method",
    1280,
    "no-preference",
  );
  const entry = button(preview, method.label);
  await draft(preview).fill("An unrelated draft");
  await entry.click();
  const intro = preview.getByRole("region", { name: method.introTitle });
  await expect(intro).toBeVisible();
  const newChat = preview.locator(".conversations").getByRole("button", {
    name: "New conversation",
    exact: true,
  });
  const point = await newChat.boundingBox();
  expect(point).not.toBeNull();
  const clickBehindOverlay = () =>
    preview.mouse.click(
      point!.x + point!.width / 2,
      point!.y + point!.height / 2,
    );
  await clickBehindOverlay();
  await expect(intro).toBeVisible();
  await button(preview, method.introAction).click();
  const overlay = preview.getByRole("region", { name: method.filesTitle });
  const cue = preview.locator(".guide-cue");
  await expect(overlay).toBeVisible();
  await expect(cue).toHaveCSS("animation-iteration-count", "2");
  await cue.evaluate((node) => {
    const animation = node.getAnimations()[0]!;
    animation.pause();
    animation.currentTime = 320;
  });
  await expect
    .poll(() => cue.evaluate((node) => Number(getComputedStyle(node).opacity)))
    .toBeGreaterThan(0.2);
  await preview.screenshot({ path: info.outputPath("guide-action-cue.png") });
  await clickBehindOverlay();
  await expect(overlay).toBeVisible();
  await expect(button(preview, "Files")).toBeFocused();
  await button(preview, method.close).click();
  await expect(overlay).toHaveCount(0);
  await expect(entry).toBeFocused();
  await expect(draft(preview)).toHaveValue("An unrelated draft");
});

test("can close the guide before creating the file in a narrow window", async ({
  page,
}, info) => {
  const method = steps.workingMethod;
  const preview = await open(page, "first-day-working-method", 440);
  await suggestions(preview)
    .getByRole("button", { name: method.label })
    .click();
  await button(preview, method.introAction).click();
  const navigation = preview.getByRole("button", {
    name: /^Workspace navigation:/,
  });
  await expect(navigation).toBeFocused();
  await navigation.click();
  const drawer = preview.getByRole("dialog", { name: "Workspace navigation" });
  await expect(
    drawer.getByRole("button", { name: "Files", exact: true }),
  ).toBeFocused();
  await drawer
    .getByRole("button", { name: "Files", exact: true })
    .press("Enter");
  await expect(button(preview, "working-method.md")).toBeFocused();
  await preview.screenshot({ path: info.outputPath("guide-narrow.png") });
  await preview.keyboard.press("Escape");
  await expect(
    preview.getByRole("region", { name: method.findTitle }),
  ).toHaveCount(0);
  await expect(button(preview, "working-method.md")).toHaveCount(0);
  await expect(
    preview.getByRole("searchbox", { name: "Filter files by name" }),
  ).toBeFocused();
  await preview
    .getByRole("button", { name: "Open navigation", exact: true })
    .click();
  await button(preview, method.backToChat).click();
  await expect(
    suggestions(preview).getByRole("button", { name: method.label }),
  ).toBeVisible();
});

test("shows an existing working rule without changing it", async ({ page }) => {
  const method = steps.workingMethod;
  const preview = await open(page, "first-day-working-method-existing", 1280);
  await openWorkingMethod(preview);
  await expect(
    preview.getByText(
      "Keep new ideas for an existing project in its project note.",
      { exact: true },
    ),
  ).toBeVisible();
  await button(preview, method.draftButton).click();
  await expect(draft(preview)).toHaveValue(method.reviewPrompt);
  await button(preview, "Files").click();
  await expect(
    preview.getByText(
      "Keep new ideas for an existing project in its project note.",
      { exact: true },
    ),
  ).toBeVisible();
});

test("reanchors the guide when the sidebar becomes a drawer", async ({
  page,
}, info) => {
  const method = steps.workingMethod;
  const preview = await open(page, "first-day-working-method", 1280);
  await button(preview, method.label).click();
  await button(preview, method.introAction).click();
  await expect(button(preview, "Files")).toBeFocused();
  await preview.setViewportSize({ width: 320, height: 480 });
  const navigation = preview.getByRole("button", {
    name: /^Workspace navigation:/,
  });
  await expect(navigation).toBeFocused();
  await expect(
    preview.getByRole("region", { name: method.navigationTitle }),
  ).toBeVisible();
  await navigation.click();
  const drawer = preview.getByRole("dialog", { name: "Workspace navigation" });
  await expect(
    drawer.getByRole("region", { name: method.filesTitle }),
  ).toBeInViewport({ ratio: 1 });
  await drawer.getByRole("button", { name: "Files", exact: true }).click();
  await button(preview, "working-method.md").click();
  const guide = preview.getByRole("region", { name: method.documentTitle });
  await expect(guide).toBeInViewport({ ratio: 1 });
  await preview.screenshot({
    path: info.outputPath("guide-document-narrow.png"),
  });
  await guide.getByRole("button", { name: method.draftButton }).click();
  await expect(draft(preview)).toHaveValue(method.prompt);
});

test("lists Welcome, the four setup steps and the working method guide", async ({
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
    steps.workingMethod.scenario,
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
  await expect(button(preview, steps.workingMethod.label)).toBeVisible();
  await expect(button(preview, steps.items.week.label)).toHaveCount(0);
  await showMore(preview);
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
        .locator("img")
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
  await expect(button(preview, steps.workingMethod.label)).toBeVisible();
  await expect(suggestions(preview).getByRole("listitem")).toHaveCount(0);
  await expect(draft(preview)).toBeInViewport({ ratio: 1 });
  await preview.screenshot({ path: info.outputPath("first-steps-narrow.png") });
  await preview.setViewportSize({ width: 360, height: 640 });
  expect(
    await suggestions(preview).evaluate(
      (panel) => panel.scrollWidth <= panel.clientWidth,
    ),
  ).toBe(true);
  await showMore(preview);
  await expect(suggestions(preview).getByRole("listitem")).toHaveCount(5);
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
  await showMore(preview);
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
  await showMore(preview);
  await expect(suggestions(preview).getByRole("listitem")).toHaveCount(4);
  await expect(
    suggestions(preview).getByRole("button", {
      name: steps.items.week.label,
      exact: true,
    }),
  ).toHaveCount(0);
});

test("opens each suggestion as an unsent draft and restores the greeting when no first steps remain", async ({
  page,
}, info) => {
  const preview = await open(page, "first-day-context", 1280);
  await button(preview, copy.open).click();
  const entries = Object.values(steps.items);
  for (const [index, item] of entries.entries()) {
    await showMore(preview);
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
  await openWorkingMethod(preview);
  await button(preview, steps.workingMethod.draftButton).click();
  await newConversation(preview);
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
