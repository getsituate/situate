import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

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

  test("pinching does not change the app's scale", async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "chromium", "Pinch input requires Chromium CDP.");
    await workspaceFixture(page, { ...shellState, mobile: true });
    await page.goto("/");
    await expect(page.locator(".topic-window")).toBeVisible();
    const cdp = await page.context().newCDPSession(page);
    for (const scaleFactor of [2, 0.5]) {
      await cdp.send("Input.synthesizePinchGesture", {
        x: 195,
        y: 422,
        scaleFactor,
        gestureSourceType: "touch",
      });
      expect(await page.evaluate(() => window.visualViewport?.scale)).toBe(1);
    }
  });
});
