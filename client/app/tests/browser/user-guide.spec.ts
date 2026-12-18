import { t } from "@situate/localization";
import type { LayoutDocument } from "../../src/layout/storage";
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

for (const mode of ["chat", "plugin development"] as const) {
  test(`a guide link opens the article from ${mode}`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const title = "Using Situate";
    const href = "situate://guide/create-a-workspace";
    const development = mode === "plugin development";
    await workspaceFixture(page, shellState, {
      aiConnection: { provider: "openai", endpoint: null },
      aiModel: "gpt-5.4",
      aiConversations: [
        {
          id: development ? "44444444-4444-4444-8444-444444444444" : "legacy",
          title,
          draft: "",
          development: development
            ? { version: 2, originConversationId: "legacy" }
            : undefined,
          messages: [
            {
              role: "user",
              content: "How do I set up a workspace?",
              timestamp: 1,
            },
            {
              role: "assistant",
              content: [{ type: "text", text: `[${guideTitle}](${href})` }],
              timestamp: 2,
              usage: null,
              stopReason: "stop",
            },
          ],
        },
      ],
    });
    await page.goto("/");
    const appUrl = page.url();
    await page.getByRole("button", { name: title, exact: true }).click();
    if (development)
      await expect(page.locator(".plugin-development")).toBeVisible();
    const link = page.getByRole("link", { name: guideTitle, exact: true });
    await expect(link).toHaveAttribute("href", href);
    if (development) await link.press("Enter");
    else await link.click();
    await expect(
      page.getByRole("heading", { name: guideTitle, exact: true }),
    ).toBeVisible();
    await expect(page).toHaveURL(appUrl);
    await page
      .getByRole("button", { name: "Back in this pane", exact: true })
      .click();
    await expect(link).toBeVisible();
  });
}

test("middle-click opens a guide cross-reference in a new tab", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await openSettings(page);
  await page.getByRole("button", { name: "User guide", exact: true }).click();
  await page
    .getByRole("navigation", { name: "Topics" })
    .getByRole("button", { name: guideTitle })
    .click();
  const heading = page.getByRole("heading", {
    name: "Connect an AI provider",
    exact: true,
  });
  await page
    .getByRole("link", { name: "Connect an AI provider", exact: true })
    .click({ button: "middle" });
  await expect(page.getByRole("tab")).toHaveCount(2);
  await expect(heading).toBeVisible();
  await page.getByRole("tab").first().click();
  await expect(
    page.getByRole("heading", { name: guideTitle, exact: true }),
  ).toBeVisible();
});

test("user guide is a pane view with article history and retained work @visual-desktop", async ({
  page,
  visual,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  const requested: string[] = [];
  page.on("request", (request) =>
    requested.push(new URL(request.url()).pathname),
  );
  await page.goto("/");
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  await draft.fill("Outline the weekend planting plan.");
  await openSettings(page);

  const entry = page.getByRole("button", { name: "User guide", exact: true });
  await expect(entry).toBeVisible();
  const about = page.getByRole("button", {
    name: "About Situate",
    exact: true,
  });
  const aboutIcon = await about.locator("svg path").getAttribute("d");
  expect(aboutIcon).toBeTruthy();
  await expect(entry.locator("svg path")).toHaveAttribute("d", /.+/);
  await expect(entry.locator("svg path")).not.toHaveAttribute("d", aboutIcon!);
  expect(requested).not.toContain("/user-guide/content.json");
  await entry.click();
  const pane = page
    .locator(".pane-tile")
    .filter({ has: page.locator(".guide-view") });
  const overview = pane.getByRole("heading", {
    name: "User guide",
    exact: true,
  });
  await expect(overview).toBeVisible();
  await expect(page.getByRole("dialog", { name: "User guide" })).toHaveCount(0);
  expect(requested).toContain("/user-guide/content.json");
  await visual.capture("guide.overview");

  const topics = pane.getByRole("navigation", { name: "Topics" });
  await expect(
    topics.getByRole("button", { name: "Synchronize a workspace" }),
  ).toHaveCount(0);
  await topics.getByRole("button", { name: guideTitle }).click();
  const article = pane.getByRole("heading", { name: guideTitle, exact: true });
  await expect(article).toBeVisible();
  const selectedTopic = topics.getByRole("button", { name: guideTitle });
  await expect(selectedTopic).toHaveAttribute("aria-current", "page");
  await expect(selectedTopic).toHaveCSS("appearance", "none");
  await expect(selectedTopic).toHaveCSS("box-shadow", "none");
  await visual.capture("guide.article");

  const crossReference = pane.getByRole("link", {
    name: "Connect an AI provider",
    exact: true,
  });
  await crossReference.scrollIntoViewIfNeeded();
  await expect
    .poll(() =>
      pane.locator(".guide-reader").evaluate((area) => area.scrollTop),
    )
    .toBeGreaterThan(0);
  await crossReference.click();
  await expect(
    pane.getByRole("heading", { name: "Connect an AI provider", exact: true }),
  ).toBeVisible();
  const back = page.getByRole("button", {
    name: "Back in this pane",
    exact: true,
  });
  const forward = page.getByRole("button", {
    name: "Forward in this pane",
    exact: true,
  });
  await back.click();
  await expect(article).toBeVisible();
  await expect
    .poll(() =>
      pane.locator(".guide-reader").evaluate((area) => area.scrollTop),
    )
    .toBeGreaterThan(0);
  await back.click();
  await expect(overview).toBeVisible();
  await forward.click();
  await expect(article).toBeVisible();
  for (let step = 0; step < 3; step++) {
    await page
      .getByRole("button", { name: "Back in this pane", exact: true })
      .click();
  }
  await expect(draft).toHaveValue("Outline the weekend planting plan.");

  await page
    .getByRole("button", { name: "Pane layout: New chat", exact: true })
    .click();
  await page
    .getByRole("menuitem", { name: "Add pane to the right", exact: true })
    .click();
  const chooser = page.getByRole("region", { name: "Open a view" });
  await chooser.getByRole("button", { name: "All views", exact: true }).click();
  await expect(
    chooser.getByRole("heading", { name: "All views" }),
  ).toBeVisible();
  await expect(
    chooser.getByRole("button", { name: "User guide", exact: true }),
  ).toHaveCount(0);
  await chooser.getByRole("button", { name: "Settings", exact: true }).click();
  await entry.click();
  await expect(overview).toBeVisible();
  await expect(pane.getByRole("button", { name: "All topics" })).toBeVisible();
  await expect(draft).toBeVisible();
  await expect(draft).toHaveValue("Outline the weekend planting plan.");
  await visual.capture("guide.split");
  await expect
    .poll(() =>
      page.evaluate(async () => {
        const { data } = await window.__layoutTest.stored("garden");
        const stored = data as LayoutDocument | null;
        const tab = stored?.layout.tabs.find(
          ({ id }) => id === stored.layout.activeTabId,
        );
        return (
          tab?.panes.length === 2 &&
          tab.panes.some(({ navigation }) => {
            const target = navigation.entries[navigation.cursor]?.target;
            return (
              target?.kind === "view" &&
              target.viewId === "user-guide" &&
              target.contentId === undefined
            );
          })
        );
      }),
    )
    .toBe(true);
  await page.reload();
  await expect(overview).toBeVisible();
  await expect(draft).toHaveValue("Outline the weekend planting plan.");
});

test("working-method examples in the guide remain selectable", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await openSettings(page);
  await page.getByRole("button", { name: "User guide", exact: true }).click();
  const guide = page.locator(".guide-view");
  await guide
    .getByRole("navigation", { name: "Topics" })
    .getByRole("button", { name: guideTitle, exact: true })
    .click();
  await guide.getByRole("link", { name: "working rules", exact: true }).click();

  const sample = guide.locator(".guide-input pre");
  await expect(
    guide.getByText("Example message", { exact: true }),
  ).toBeVisible();
  await expect(sample).toHaveCSS("white-space", "pre-wrap");
  const proseFont = await guide
    .locator(".guide-prose")
    .evaluate((element) => getComputedStyle(element).fontFamily);
  await expect(sample).toHaveCSS("font-family", proseFont);
  await sample.selectText();
  expect(await page.evaluate(() => getSelection()?.toString())).toBe(
    "Update my working method: Keep new ideas for an existing project in its project note. Leave my current notes where they are.",
  );
});

test(
  "German readers can open a translated guide on a narrow screen",
  { tag: ["@webkit-smoke", "@visual-mobile"] },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 375, height: 850 });
    await workspaceFixture(page, shellState, {
      localization: {
        language: "de",
        formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
        writable: true,
      },
    });
    await page.goto("/");
    await expect(
      page.getByRole("textbox", { name: "Nachricht", exact: true }),
    ).toBeVisible();
    await page.getByRole("button", { name: "Navigation öffnen" }).click();
    await page
      .getByRole("button", { name: "Einstellungen", exact: true })
      .click();
    await page.getByRole("button", { name: "Handbuch", exact: true }).click();
    const guide = page.locator(".guide-view");
    await expect(
      guide.getByRole("heading", { name: "Handbuch", exact: true }),
    ).toBeVisible();
    await visual.capture("guide.overview");
    const toggle = guide.getByRole("button", { name: "Alle Themen" });
    await toggle.press("Enter");
    await expect(
      guide.getByRole("navigation", { name: "Themen" }),
    ).toBeVisible();
    await toggle.press("Escape");
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(toggle).toBeFocused();
    await toggle.click();
    const translatedTitle = "Deinen ersten Arbeitsbereich erstellen";
    const topics = guide.getByRole("navigation", { name: "Themen" });
    await expect(
      topics.getByText("Arbeitsbereiche", { exact: true }),
    ).toBeVisible();
    await visual.capture("guide.topics");
    await topics.getByRole("button", { name: translatedTitle }).click();
    await expect(
      guide.getByRole("heading", { name: translatedTitle }),
    ).toHaveAttribute("lang", "de");
    await expect(guide.locator(".guide-language")).toHaveCount(0);
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await visual.capture("guide.article");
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
  const guide = page.locator(".guide-view");
  await expect(
    guide.getByRole("heading", { name: "Connect an AI provider", exact: true }),
  ).toBeAttached();
  await expect(
    guide.getByRole("heading", {
      name: "If the connection or model doesn’t work",
      exact: true,
    }),
  ).toBeInViewport();
  const recommended = guide.locator(".admonitionblock.tip").filter({
    hasText: "Choose Recommended when it’s available.",
  });
  const label = recommended.getByText("Tip", { exact: true });
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 850 });
    await expect(label).toBeVisible();
    await expect(recommended).toHaveCSS("border-inline-start-width", "0px");
    await expect
      .poll(() =>
        recommended.evaluate((box) => {
          const label = box
            .querySelector(".guide-callout-label")!
            .getBoundingClientRect();
          const body = box
            .querySelector(".guide-callout-body")!
            .getBoundingClientRect();
          return body.left - label.left < 1 && body.top > label.top;
        }),
      )
      .toBe(width === 390);
    expect(
      await recommended.evaluate((box) => box.scrollWidth <= box.clientWidth),
    ).toBe(true);
  }
  await page
    .getByRole("button", { name: "Back in this pane", exact: true })
    .click();
  await expect(guide).toBeHidden();
  await expect(help).toBeVisible();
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
    const guide = page.locator(".guide-view");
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

test("user guide load failure keeps recovery in the pane @visual-desktop", async ({
  page,
  visual,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.route("**/user-guide/content.json", (route) => route.abort(), {
    times: 1,
  });
  await page.goto("/");
  await openSettings(page);
  await page.getByRole("button", { name: "User guide", exact: true }).click();
  const error = page.getByRole("region", { name: "User guide unavailable" });
  await expect(error).toBeVisible();
  await visual.capture("guide.unavailable");
  await error.getByRole("button", { name: "Try again", exact: true }).click();
  const guide = page.locator(".guide-view");
  await expect(
    guide.getByRole("heading", { name: "User guide", exact: true }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "Back in this pane", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Settings", exact: true }),
  ).toBeVisible();
});
