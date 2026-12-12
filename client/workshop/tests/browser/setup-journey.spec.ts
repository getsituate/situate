import { selectOption } from "./select";
import { expect, test } from "./test";
import copy from "../../src/localization/en.first-day.json" with { type: "json" };
import firstSteps from "../../src/localization/en.first-steps.json" with { type: "json" };
import finaleCopy from "../../src/localization/en.setup-finale.json" with { type: "json" };

test("keeps Bend through the model check, About you, and the workspace celebration", async ({
  page,
}, info) => {
  await page.goto("/?workshop=controls&scenario=first-entry-model");
  const opened = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await opened;
  await preview.setViewportSize({ width: 1280, height: 900 });
  await preview.emulateMedia({ reducedMotion: "no-preference" });
  const setup = preview.locator(".workspace-setup");
  const frame = (await setup.locator(".setup-frame").elementHandle())!;
  const actor = (await setup.locator(".actor svg").elementHandle())!;
  const body = setup.locator('[data-bend-part="body"]');
  const originalBody = await body.evaluate((node) => node.outerHTML);
  const progress = setup.locator('.setup-steps [aria-current="step"]');
  const illustration = setup.locator(".setup-illustration");

  await selectOption(
    preview.getByLabel("Model for setup", { exact: true }),
    "example-chat",
  );
  await preview
    .getByRole("button", { name: "Check model and begin", exact: true })
    .click();
  await expect(
    preview.getByRole("heading", { name: copy.explanationHeading }),
  ).toBeVisible();
  await expect(progress).toContainText(copy.steps[2]!);
  await expect(setup).toHaveAttribute("data-transitioning", "false");
  await expect(illustration).toBeHidden();
  expect(await frame.evaluate((node) => node.isConnected)).toBe(true);
  expect(await actor.evaluate((node) => node.isConnected)).toBe(true);
  await preview.screenshot({ path: info.outputPath("setup-step-three.png") });

  const next = preview.getByRole("button", { name: copy.next, exact: true });
  await next.click();
  await expect(
    preview.getByRole("heading", { name: copy.pluginHeading }),
  ).toBeFocused();
  await expect(progress).toContainText(copy.steps[2]!);
  await expect(setup).toHaveAttribute("data-transitioning", "false");
  await next.click();
  await expect(
    preview.getByRole("heading", { name: copy.contextTitle }),
  ).toBeFocused();
  await expect(progress).toContainText(copy.steps[3]!);
  await expect(setup).toHaveAttribute("data-transitioning", "false");
  await expect(illustration).toBeVisible();
  await expect(illustration).toHaveAttribute("data-position", "3");
  expect(await frame.evaluate((node) => node.isConnected)).toBe(true);
  expect(await actor.evaluate((node) => node.isConnected)).toBe(true);
  expect(await body.evaluate((node) => node.outerHTML)).toBe(originalBody);
  await preview.screenshot({ path: info.outputPath("setup-step-four.png") });

  await preview.getByRole("button", { name: copy.open, exact: true }).click();
  const destination = preview.locator(".workspace-destination");
  await expect(destination).toHaveAttribute("inert", "");
  const workspace = (await destination.elementHandle())!;
  await expect(setup.locator(".setup-frame")).toHaveClass(/finale-frame/);
  const slider = page.getByLabel(finaleCopy.controls.frame, { exact: true });
  for (const time of [1750, 5000]) {
    await slider.evaluate((element, value) => {
      (element as HTMLInputElement).value = String(value);
      element.dispatchEvent(new Event("input", { bubbles: true }));
    }, time);
    await expect(setup).toHaveAttribute("data-finale-time", String(time));
    expect(await actor.evaluate((node) => node.isConnected)).toBe(true);
    expect(
      await destination.evaluate((node) => (node as HTMLElement).offsetTop),
    ).toBe(0);
    await preview.screenshot({
      path: info.outputPath(`setup-finale-${time}.png`),
    });
  }
  await preview.getByRole("button", { name: finaleCopy.skip }).click();
  await expect(setup).toHaveCount(0);
  await expect(destination).not.toHaveAttribute("inert");
  expect(await workspace.evaluate((node) => node.isConnected)).toBe(true);
  await expect(
    preview.getByRole("heading", { name: firstSteps.heading }),
  ).toBeFocused();
  await preview.reload();
  await expect(
    preview.getByRole("heading", { name: firstSteps.heading }),
  ).toBeVisible();
  await expect(setup).toHaveCount(0);
});

test("pauses and finishes the workspace celebration in a narrow window", async ({
  page,
}, info) => {
  await page.goto("/?workshop=controls&scenario=first-day-context");
  const opened = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await opened;
  await preview.setViewportSize({ width: 520, height: 630 });
  await preview.emulateMedia({ reducedMotion: "no-preference" });
  await preview.getByRole("button", { name: copy.open, exact: true }).click();
  const setup = preview.locator(".workspace-setup");
  await expect(
    preview.getByRole("button", { name: finaleCopy.skip }),
  ).toBeFocused();
  await preview
    .getByRole("button", { name: finaleCopy.pause, exact: true })
    .click();
  const resume = preview.getByRole("button", {
    name: finaleCopy.resume,
    exact: true,
  });
  await expect(resume).toHaveAttribute("aria-pressed", "true");
  await expect(resume).toBeInViewport();
  const slider = page.getByLabel(finaleCopy.controls.frame, { exact: true });
  await slider.evaluate((element) => {
    (element as HTMLInputElement).value = "1750";
    element.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await expect(setup).toHaveAttribute("data-finale-time", "1750");
  await preview.screenshot({
    path: info.outputPath("setup-finale-narrow.png"),
  });
  await page
    .getByRole("button", { name: finaleCopy.controls.replay, exact: true })
    .click();
  await expect(setup).toHaveCount(0, { timeout: 9000 });
  await expect(
    preview.getByRole("heading", { name: firstSteps.heading }),
  ).toBeFocused();
  await expect(
    preview.getByRole("textbox", { name: "Message" }),
  ).toBeInViewport();
});
