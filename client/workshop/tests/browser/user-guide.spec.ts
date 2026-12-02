import { existsSync } from "node:fs";
import { expect, test } from "./test";

test.skip(
  !existsSync(
    new URL("../../src/user-guide/generated/manual.json", import.meta.url),
  ),
  "Generate the workshop manual to exercise the guide.",
);

test("opens the Anthropic terms in a separate tab", async ({ page }) => {
  const termsUrl = "https://www.anthropic.com/legal/consumer-terms";
  await page
    .context()
    .route(termsUrl, (route) =>
      route.fulfill({ contentType: "text/plain", body: "Consumer terms" }),
    );
  await page.goto("/?workshop=controls&scenario=settings-user-guide");
  const popup = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await popup;
  const topics = preview.getByRole("navigation", { name: "Topics" });
  await topics.getByText("AI & models", { exact: true }).click();
  await topics
    .getByRole("button", { name: "Connect Anthropic to Situate" })
    .click();
  const newTab = preview.context().waitForEvent("page");
  await preview
    .getByRole("link", { name: "Anthropic’s Consumer Terms of Service" })
    .click();
  const terms = await newTab;
  await expect(terms).toHaveURL(termsUrl);
  await expect(
    preview.getByRole("heading", { name: "Connect Anthropic to Situate" }),
  ).toBeVisible();
  await terms.close();
});

for (const width of [1280, 390]) {
  test(`opens the workspace setup guide offline at ${width}px`, async ({
    page,
  }) => {
    await page.goto("/?workshop=controls&scenario=settings-user-guide");
    const popup = page.waitForEvent("popup");
    await page
      .getByRole("button", { name: "Open preview", exact: true })
      .click();
    const preview = await popup;
    await preview.setViewportSize({ width, height: 820 });
    const heading = preview.getByRole("heading", { name: "User guide" });
    await expect(heading).toBeFocused();
    await preview.context().setOffline(true);
    await preview
      .locator(".guide-featured-primary")
      .getByRole("button", { name: "Set up your first workspace" })
      .click();
    await expect(
      preview.getByRole("heading", { name: "Set up your first workspace" }),
    ).toBeFocused();
    await expect(
      preview.getByRole("heading", {
        name: "Connect an AI provider and check your model",
      }),
    ).toBeVisible();
    await preview
      .getByRole("link", { name: "Connect an AI provider", exact: true })
      .click();
    const recommended = preview.locator(".admonitionblock.tip");
    const label = recommended.getByText("Tip", { exact: true });
    const advice = recommended.getByText(
      "Choose Recommended when it’s available.",
      { exact: false },
    );
    await expect(label).toBeVisible();
    await expect(advice).toBeVisible();
    await expect(recommended).toHaveCSS("border-inline-start-width", "0px");
    const labelBox = (await label.boundingBox())!;
    const adviceBox = (await advice.boundingBox())!;
    if (width === 390) {
      expect(adviceBox.y).toBeGreaterThan(labelBox.y);
      expect(adviceBox.x).toBeCloseTo(labelBox.x);
    } else {
      expect(adviceBox.x).toBeGreaterThan(labelBox.x + labelBox.width);
    }
    expect(
      await recommended.evaluate((box) => box.scrollWidth <= box.clientWidth),
    ).toBe(true);
    const topics = preview.getByRole("button", { name: "All topics" });
    if (await topics.isVisible()) await topics.click();
    await preview.getByText("Guide samples", { exact: true }).click();
    await preview.getByText("Reading examples", { exact: true }).click();
    await preview
      .getByRole("button", { name: "Plan a balcony project" })
      .click();
    await expect(
      preview.getByRole("heading", { name: "Plan a balcony project" }),
    ).toBeFocused();
    const input = preview.locator(".guide-input pre");
    const quote = preview.getByRole("blockquote");
    const code = preview.locator(".listingblock pre");
    await expect(code.locator("code")).toHaveAttribute("data-lang", "markdown");
    await expect(preview.locator("table caption")).toHaveText(
      "Table 1. First checks",
    );
    await expect(preview.locator("mark")).toHaveText("direct sun");
    await expect(
      preview.getByText("Example message", { exact: true }),
    ).toBeVisible();
    await expect(input).toHaveCSS("white-space", "pre-wrap");
    await expect(input).toHaveCSS("font-style", "normal");
    await expect(quote).toHaveCSS("font-style", "italic");
    expect(
      await input.evaluate((element) => getComputedStyle(element).fontFamily),
    ).not.toBe(
      await code.evaluate((element) => getComputedStyle(element).fontFamily),
    );
    await input.selectText();
    expect(await preview.evaluate(() => getSelection()?.toString())).toBe(
      "Start a note called Plan the balcony. Record that I want to measure the space by the railing.",
    );
    const image = preview.getByRole("img", { name: /balcony note shows/ });
    await expect
      .poll(() =>
        image.evaluate((img) => (img as HTMLImageElement).naturalWidth),
      )
      .toBeGreaterThan(0);
    expect(
      await preview
        .locator(".guide-prose")
        .evaluate((article) => article.scrollWidth <= article.clientWidth),
    ).toBe(true);
    await preview.getByRole("button", { name: "Back to settings" }).click();
    await expect(
      preview
        .getByRole("navigation", { name: "Settings categories" })
        .getByRole("button", { name: "User guide" }),
    ).toBeFocused();
  });
}
