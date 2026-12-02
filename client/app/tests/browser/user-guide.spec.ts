import { t } from "@situate/localization";
import { expect, test, type Page } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

test.use({ localizationMode: "real" });

const guideTitle = "Set up your first workspace";

async function openSettings(page: Page) {
  const navigation = page.getByRole("button", {
    name: t("navigation.openNavigation"),
  });
  await expect(
    page.getByRole("textbox", { name: t("navigation.message"), exact: true }),
  ).toBeVisible();
  if (await navigation.isVisible()) await navigation.click();
  await page
    .getByRole("button", { name: t("navigation.settings"), exact: true })
    .click();
}

test("the app opens the bundled workspace guide from Settings without losing the draft", async ({
  page,
}) => {
  await workspaceFixture(page, shellState);
  const requested: string[] = [];
  page.on("request", (request) =>
    requested.push(new URL(request.url()).pathname),
  );
  await page.goto("/");
  const draft = page.getByRole("textbox", {
    name: t("navigation.message"),
    exact: true,
  });
  await draft.fill("Outline the weekend planting plan.");
  await openSettings(page);

  const entry = page.getByRole("button", { name: "User guide", exact: true });
  await expect(entry).toBeVisible();
  expect(requested).not.toContain("/user-guide/content.json");
  await entry.click();
  const guide = page.getByRole("dialog", { name: "User guide" });
  await expect(
    guide.getByRole("heading", { name: "User guide" }),
  ).toBeFocused();
  expect(requested).toContain("/user-guide/content.json");

  const article = guide
    .getByRole("navigation", { name: "Topics" })
    .getByRole("button", { name: guideTitle });
  await article.click();
  await expect(guide.getByRole("heading", { name: guideTitle })).toBeFocused();
  await expect(
    guide.getByRole("heading", {
      name: "Connect an AI provider and check your model",
    }),
  ).toBeVisible();
  await expect(article).toHaveAttribute("aria-current", "page");
  const input = guide.locator(".guide-input pre");
  await expect(
    guide.getByText("Example answer", { exact: true }),
  ).toBeVisible();
  await expect(input).toHaveCSS("white-space", "pre-wrap");
  const proseFont = await guide
    .locator(".guide-prose")
    .evaluate((element) => getComputedStyle(element).fontFamily);
  await expect(input).toHaveCSS("font-family", proseFont);
  await input.selectText();
  expect(await page.evaluate(() => getSelection()?.toString())).toBe(
    "I want one place for everyday tasks, projects at home, and notes I want to keep. I’d like to jot things down quickly and, when I sit down to plan my week, see what still needs doing.",
  );
  await page.evaluate(() => getSelection()?.removeAllRanges());
  await page.keyboard.press("Escape");
  await expect(guide).toBeHidden();
  await expect(entry).toBeFocused();

  await page
    .getByRole("button", { name: "Back in this pane", exact: true })
    .click();
  await expect(draft).toHaveValue("Outline the weekend planting plan.");
});

test(
  "German controls identify English-only content on a narrow screen",
  { tag: "@webkit-smoke" },
  async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 850 });
    await workspaceFixture(page, shellState, {
      localization: {
        language: "de",
        formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
        writable: true,
      },
    });
    await page.goto("/");
    await page.getByRole("button", { name: "Navigation öffnen" }).click();
    await page
      .getByRole("button", { name: "Einstellungen", exact: true })
      .click();
    await page.getByRole("button", { name: "Handbuch", exact: true }).click();
    const guide = page.getByRole("dialog", { name: "Handbuch" });
    const toggle = guide.getByRole("button", { name: "Alle Themen" });
    await toggle.click();
    await expect(
      guide.getByRole("navigation", { name: "Themen" }),
    ).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(toggle).toBeFocused();
    await guide.getByRole("button", { name: guideTitle }).click();
    await expect(
      guide.getByRole("heading", { name: guideTitle }),
    ).toHaveAttribute("lang", "en");
    await expect(
      guide.getByText("Diese Anleitung ist nur auf Englisch verfügbar."),
    ).toBeVisible();
  },
);

test("connection help opens troubleshooting and returns to the connection", async ({
  page,
}) => {
  await workspaceFixture(page, shellState, {
    aiConnection: { provider: "openai", label: "Personal", endpoint: null },
  });
  await page.goto("/");
  await openSettings(page);
  await page.getByRole("button", { name: "AI & models", exact: true }).click();
  await page.getByRole("button", { name: "Manage", exact: true }).click();
  const forget = page.getByRole("button", {
    name: "Forget on this device",
    exact: true,
  });
  await forget.click();
  await forget.click();

  const help = page.getByRole("button", {
    name: "Connection help",
    exact: true,
  });
  await help.click();
  const guide = page.getByRole("dialog", { name: "User guide" });
  await expect(
    guide.getByRole("heading", { name: "Connect an AI provider", exact: true }),
  ).toBeAttached();
  await expect(
    guide.getByRole("heading", {
      name: "If the connection or model doesn’t work",
      exact: true,
    }),
  ).toBeFocused();
  const recommended = guide.locator(".admonitionblock.tip").filter({
    hasText: "Choose Recommended when it’s available.",
  });
  const label = recommended.getByText("Tip", { exact: true });
  const advice = recommended.locator(".guide-callout-body");
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 850 });
    await expect(label).toBeVisible();
    await expect(recommended).toHaveCSS("border-inline-start-width", "0px");
    const labelBounds = (await label.boundingBox())!;
    const adviceBounds = (await advice.boundingBox())!;
    if (width === 390) {
      expect(adviceBounds.x).toBeCloseTo(labelBounds.x);
      expect(adviceBounds.y).toBeGreaterThan(labelBounds.y);
    } else {
      expect(adviceBounds.x).toBeGreaterThan(labelBounds.x + labelBounds.width);
    }
    expect(
      await recommended.evaluate((box) => box.scrollWidth <= box.clientWidth),
    ).toBe(true);
  }
  await guide.getByRole("button", { name: "Back to AI & models" }).click();
  await expect(guide).toBeHidden();
  await expect(help).toBeFocused();
});

for (const failOpenWebLink of [false, true]) {
  test(`opening Anthropic’s terms keeps the guide open (failure: ${failOpenWebLink})`, async ({
    page,
  }) => {
    await workspaceFixture(page, shellState, { failOpenWebLink });
    await page.goto("/");
    const appUrl = page.url();
    await openSettings(page);
    await page.getByRole("button", { name: "User guide", exact: true }).click();
    const guide = page.getByRole("dialog", { name: "User guide" });
    const topics = guide.getByRole("navigation", { name: "Topics" });
    await topics.getByText("AI & models", { exact: true }).click();
    await topics
      .getByRole("button", { name: "Connect Anthropic to Situate" })
      .click();

    const href = "https://www.anthropic.com/legal/consumer-terms";
    const terms = guide.getByRole("link", {
      name: "Anthropic’s Consumer Terms of Service",
    });
    await expect(terms).toHaveAttribute("href", href);
    await terms.press("Enter");
    await expect
      .poll(() =>
        page.evaluate(() =>
          Reflect.get(window, "__ipcCalls")
            .filter(
              (call: { command: string }) => call.command === "open_web_link",
            )
            .map((call: { args: unknown }) => call.args),
        ),
      )
      .toEqual([{ href }]);
    if (failOpenWebLink) {
      const error = page.getByRole("dialog", {
        name: t("errorRecovery.operationTitle"),
      });
      await expect(error).toContainText(t("native.files.external.openFailed"));
      await error
        .getByRole("button", { name: t("errorRecovery.dismiss") })
        .click();
      await expect(error).toBeHidden();
    }
    await expect(terms).toBeVisible();
    await expect(page).toHaveURL(appUrl);
  });
}

test("a failed guide load uses the standard recovery dialog and returns to Settings", async ({
  page,
}) => {
  await workspaceFixture(page, shellState);
  await page.route("**/user-guide/content.json", (route) => route.abort());
  await page.goto("/");
  await openSettings(page);
  const entry = page.getByRole("button", { name: "User guide", exact: true });
  await entry.click();
  const error = page.getByRole("dialog", { name: t("errorRecovery.title") });
  await expect(error).toBeVisible();
  await expect(page.getByRole("dialog", { name: "User guide" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(error).toBeHidden();
  await expect(entry).toBeFocused();
});
