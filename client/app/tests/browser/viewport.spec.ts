import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";
import { onboardingFixture } from "./onboarding-fixture";

test.use({ localizationMode: "real" });

test(
  "startup uses compatible viewport directives without browser warnings",
  { tag: "@webkit-smoke" },
  async ({ page, browserName }) => {
    const diagnostics: string[] = [];
    page.on("pageerror", (error) => diagnostics.push(error.message));
    page.on("console", (message) => {
      if (["warning", "error"].includes(message.type()))
        diagnostics.push(message.text());
    });
    await workspaceFixture(page, shellState);
    await page.goto("/");
    await expect(page.locator(".topic-window")).toBeVisible();
    const viewport =
      "width=device-width, initial-scale=1.0, minimum-scale=1.0, maximum-scale=1.0, user-scalable=no, viewport-fit=cover";
    await expect(page.locator('meta[name="viewport"]')).toHaveAttribute(
      "content",
      browserName === "chromium"
        ? `${viewport}, interactive-widget=resizes-content`
        : viewport,
    );
    expect(diagnostics).toEqual([]);
  },
);

test.describe("touch viewport", () => {
  test.use({
    isMobile: true,
    hasTouch: true,
    viewport: { width: 390, height: 844 },
  });

  test("pinching keeps onboarding at its initial scale", async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "chromium", "Pinch input requires Chromium CDP.");
    await onboardingFixture(page, { flow: "firstDay" });
    await page.goto("/");
    await expect(
      page.getByRole("heading", { name: "Choose a model" }),
    ).toBeVisible();
    const cdp = await page.context().newCDPSession(page);
    const fingers = (distance: number) => [
      { x: 195 - distance, y: 422, id: 1 },
      { x: 195 + distance, y: 422, id: 2 },
    ];
    await cdp.send("Input.dispatchTouchEvent", {
      type: "touchStart",
      touchPoints: fingers(32),
    });
    for (const distance of [48, 64, 80, 96, 112, 128]) {
      await cdp.send("Input.dispatchTouchEvent", {
        type: "touchMove",
        touchPoints: fingers(distance),
      });
    }
    await cdp.send("Input.dispatchTouchEvent", {
      type: "touchEnd",
      touchPoints: [],
    });
    expect(await page.evaluate(() => window.visualViewport?.scale)).toBe(1);
    expect(
      await page.evaluate(() =>
        document.documentElement.style.getPropertyValue(
          "--app-viewport-height",
        ),
      ),
    ).toBe("");
  });
});
