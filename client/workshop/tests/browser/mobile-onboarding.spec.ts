import { expect, test, type Page } from "./test";
import { selectOption } from "./select";
import copy from "../../src/localization/en.first-day.json" with { type: "json" };
import steps from "../../src/localization/en.first-steps.json" with { type: "json" };
import finaleCopy from "../../src/localization/en.setup-finale.json" with { type: "json" };

const button = (page: Page, name: string | RegExp) =>
  page.getByRole("button", { name, exact: true });
const firstSteps = (page: Page) =>
  page.getByRole("heading", { name: steps.heading });
const message = (page: Page) =>
  page.getByRole("textbox", { name: "Message", exact: true });
const finale = (page: Page) => page.locator(".finale-frame");

async function open(
  controls: Page,
  scenario: string,
  profile: "ios" | "android" = "ios",
) {
  await controls.goto(
    `/?workshop=controls&scenario=${scenario}&profile=${profile}`,
  );
  const opened = controls.waitForEvent("popup");
  await button(controls, "Open preview").click();
  const preview = await opened;
  await preview.setViewportSize(
    profile === "ios"
      ? { width: 390, height: 844 }
      : { width: 412, height: 852 },
  );
  await preview.emulateMedia({ reducedMotion: "no-preference" });
  return preview;
}

test.use({ hasTouch: true });

test("mobile plays the full finale once after the model check and quiet setup", async ({
  page,
}) => {
  const preview = await open(page, "first-entry", "android");
  const setup = preview.locator(".workspace-setup");
  const step = setup.locator('[aria-current="step"]');
  await expect(step).toContainText(copy.steps[0]!);
  await expect(
    preview.locator(".fullscreen-welcome, .setup-illustration"),
  ).toHaveCount(0);
  await preview
    .getByRole("textbox", { name: "Workspace name" })
    .fill("Field journal");
  await button(preview, "Create workspace").tap();
  await expect(step).toContainText(copy.steps[1]!);
  await expect(setup).toHaveAttribute("data-transitioning", "false");
  await expect(preview.locator(".setup-illustration")).toHaveCount(0);
  await expect(button(preview, copy.open)).toHaveCount(0);
  await button(preview, /^OpenRouter\b/).tap();
  await button(preview, /^API key or token\b/).tap();
  await preview.getByLabel(/^API key or token\b/).fill("example-key-not-valid");
  await button(preview, "Connect").tap();
  await selectOption(
    preview.getByLabel("Model for setup", { exact: true }),
    "example-router",
  );
  await button(preview, "Check model and begin").tap();
  await expect(
    preview.getByRole("heading", { name: copy.explanationHeading }),
  ).toBeFocused();
  await expect(setup).toHaveAttribute("data-transitioning", "false");
  await button(preview, copy.next).tap();
  await expect(
    preview.getByRole("heading", { name: copy.pluginHeading }),
  ).toBeFocused();
  await button(preview, copy.next).tap();
  await expect(step).toContainText(copy.steps[3]!);
  await expect(preview.locator(".setup-illustration")).toHaveCount(0);
  await button(preview, copy.open).tap();
  await expect(finale(preview)).toBeVisible();
  await expect(finale(preview).locator(".setup-illustration")).toBeVisible();
  await expect(
    preview.locator(".scene-content > .workspace-destination"),
  ).toHaveAttribute("inert", "");
  await expect(finale(preview)).toHaveCount(0, { timeout: 9000 });
  await expect(firstSteps(preview)).toBeFocused();
  await expect(message(preview)).toHaveValue("");
  await expect(preview.locator(".first-steps img")).toHaveCount(0);
  await preview.reload();
  await expect(firstSteps(preview)).toBeVisible();
  await expect(finale(preview)).toHaveCount(0);
});

test("the mobile finale can be skipped without a second greeting", async ({
  page,
}, info) => {
  const preview = await open(page, "first-day-context");
  await expect(page.getByLabel("Opening the workspace on mobile")).toHaveCount(
    0,
  );
  const about = preview.getByRole("textbox", { name: copy.contextLabel });
  await about.fill("I keep field notes here.");
  await button(preview, copy.back).tap();
  await button(preview, copy.next).tap();
  await expect(about).toHaveValue("I keep field notes here.");
  await button(preview, copy.open).tap();
  const skip = finale(preview).getByRole("button", { name: finaleCopy.skip });
  await expect(skip).toBeFocused();
  await expect(skip).toBeInViewport({ ratio: 1 });
  await page
    .getByLabel(finaleCopy.controls.frame, { exact: true })
    .evaluate((element) => {
      (element as HTMLInputElement).value = "1750";
      element.dispatchEvent(new Event("input", { bubbles: true }));
    });
  await expect(preview.locator(".workspace-setup")).toHaveAttribute(
    "data-finale-time",
    "1750",
  );
  await preview.screenshot({
    path: info.outputPath("mobile-workspace-finale.png"),
  });
  await skip.tap();
  await expect(finale(preview)).toHaveCount(0);
  await expect(firstSteps(preview)).toBeFocused();
  await expect(preview.locator(".first-steps img")).toHaveCount(0);
  await message(preview).tap();
  await message(preview).fill("An unsent draft.");
  await expect(message(preview)).toHaveValue("An unsent draft.");
});

test("mobile goes directly to the chat without animation when motion is reduced", async ({
  page,
}) => {
  const preview = await open(page, "first-day-context");
  await preview.emulateMedia({ reducedMotion: "reduce" });
  await button(preview, copy.open).tap();
  await expect(firstSteps(preview)).toBeFocused();
  await expect(message(preview)).toBeInViewport();
  await expect(preview.locator(".first-steps img, .finale-frame")).toHaveCount(
    0,
  );
  await preview.emulateMedia({ reducedMotion: "no-preference" });
  await expect(finale(preview)).toHaveCount(0);
});
