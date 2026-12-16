import { expect, test, type Page } from "./test";
import {
  shellState,
  workspaceFixture,
  type NativeConversationFixture,
} from "./workspace-fixture";
import { emptyLayout, reduceLayout } from "../../src/layout/model";

test.use({ localizationMode: "real" });

async function openSplit(
  page: Page,
  { mobile = false, duplicate = false, right = "report" } = {},
) {
  let sequence = 0;
  const nextId = () => `reply-${++sequence}`;
  const target = (conversationId: string) => ({
    kind: "conversation" as const,
    conversationId,
  });
  let layout = reduceLayout(
    emptyLayout(),
    { type: "new-tab", target: target("legacy") },
    nextId,
  );
  const { id: tabId, activePaneId: paneId } = layout.tabs[0]!;
  layout = reduceLayout(
    layout,
    { type: "split", edge: "right", tabId, paneId, target: target(right) },
    nextId,
  );
  layout = reduceLayout(
    layout,
    { type: "new-tab", target: target(duplicate ? "legacy" : "books") },
    nextId,
  );
  layout = reduceLayout(layout, { type: "select-tab", tabId }, nextId);
  await page.setViewportSize(
    mobile ? { width: 390, height: 844 } : { width: 1440, height: 900 },
  );
  await workspaceFixture(
    page,
    { ...shellState, mobile },
    {
      layout: {
        records: {
          garden: {
            revision: "split-chat",
            data: { version: 1, layout, pinnedViews: [] },
          },
        },
      },
      aiConnection: {
        provider: "custom",
        endpoint: "http://localhost:8888/v1",
      },
      aiModel: "test-model",
      aiConversations: [
        { id: "legacy", title: "Garden day", draft: "" },
        { id: "report", title: "Print quotes", draft: "" },
        { id: "books", title: "Book club", draft: "" },
      ],
    },
  );
  await page.goto("/");
  const inputs = page.getByRole("textbox", { name: "Message", exact: true });
  await inputs.first().waitFor();
  await expect(inputs).toHaveCount(mobile ? 1 : 2);
}
async function start(
  page: Page,
  id: string,
  text = "What do I need to do next?",
) {
  await page.evaluate(
    async ({ id, text }) => {
      const native = Reflect.get(
        window,
        "__nativeConversationFixture",
      ) as NativeConversationFixture;
      await native.accept("garden", id, crypto.randomUUID(), {
        version: 1,
        type: "submit",
        timestamp: Date.now(),
        input: {
          text,
          attachments: [],
          references: [],
        },
      });
    },
    { id, text },
  );
}
async function finish(page: Page, id: string, text: string) {
  await page.evaluate(
    ({ id, text }) => {
      const native = Reflect.get(
        window,
        "__nativeConversationFixture",
      ) as NativeConversationFixture;
      native.finish("garden", id, text);
    },
    { id, text },
  );
}
const row = (page: Page, title: string) =>
  page.locator(".conversation-destination").filter({ hasText: title });

test(
  "a split tab shows one unread dot alongside ongoing work and clears both visible replies",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await openSplit(page);
    const tab = page.getByRole("tab").first();
    await start(page, "legacy");
    await start(page, "report");
    await page.getByRole("tab", { name: "Book club" }).click();
    await finish(page, "legacy", "Sam will open the gate at nine.");
    await expect(tab.locator(".unread-dot")).toBeVisible();
    await expect(tab.getByRole("img", { name: "Working" })).toBeVisible();
    await expect(row(page, "Garden day")).toHaveAccessibleDescription(
      "Unread reply",
    );
    await expect(row(page, "Print quotes").locator(".unread-dot")).toHaveCount(
      0,
    );
    await finish(page, "report", "North Street Print is €6 cheaper.");
    await expect(
      page.locator(".conversation-destination .unread-dot"),
    ).toHaveCount(2);
    await expect(tab.locator(".unread-dot")).toHaveCount(1);
    await expect(tab.getByRole("img", { name: "Working" })).toHaveCount(0);
    await expect(
      page.getByRole("textbox", { name: "Message", exact: true }),
    ).toBeVisible();
    await visual.capture("chat.unread-split");
    await tab.click();
    await expect(
      page.getByText("Sam will open the gate at nine."),
    ).toBeVisible();
    await expect(
      page.getByText("North Street Print is €6 cheaper."),
    ).toBeVisible();
    await expect(page.locator(".unread-dot")).toHaveCount(0);
  },
);

for (const duplicate of [false, true]) {
  test(`a scrolled-up split keeps its dot until the reply is seen ${duplicate ? "in another tab" : "in that pane"}`, async ({
    page,
  }) => {
    await openSplit(page, { duplicate });
    await start(
      page,
      "legacy",
      "Who opens the gate?\n" + "Volunteer rota and setup times. ".repeat(200),
    );
    const scroll = page.locator(".transcript-scroll").first();
    await expect
      .poll(() => scroll.evaluate((el) => el.scrollTop))
      .toBeGreaterThan(300);
    await scroll.evaluate((el) => {
      el.scrollTop = 0;
    });
    await expect(
      page.getByRole("button", { name: "Scroll to end" }),
    ).toBeVisible();
    await start(page, "report");
    await finish(page, "legacy", "Sam will open the gate at nine.");
    await finish(page, "report", "Delivery is included.");
    await expect(page.getByText("Delivery is included.")).toBeVisible();
    await expect(row(page, "Print quotes").locator(".unread-dot")).toHaveCount(
      0,
    );
    await expect(row(page, "Garden day").locator(".unread-dot")).toBeVisible();
    await expect(page.locator(".topic-tab-select .unread-dot")).toHaveCount(
      duplicate ? 2 : 1,
    );
    await expect(
      page.getByText("Sam will open the gate at nine."),
    ).not.toBeInViewport();
    if (duplicate) await page.getByRole("tab").last().click();
    else await page.getByRole("button", { name: "Scroll to end" }).click();
    await expect(
      page
        .getByText("Sam will open the gate at nine.")
        .filter({ visible: true }),
    ).toBeInViewport();
    await expect(page.locator(".unread-dot")).toHaveCount(0);
  });
}

test("scrolling to the end of a later request does not read an earlier reply", async ({
  page,
}) => {
  await openSplit(page);
  await start(page, "legacy");
  await page.getByRole("tab", { name: "Book club" }).click();
  await finish(page, "legacy", "Sam will open the gate at nine.");
  const marker = row(page, "Garden day").locator(".unread-dot");
  await expect(marker).toBeVisible();
  await start(page, "legacy", "New schedule. ".repeat(600));
  await page.getByRole("tab").first().click();
  const scroll = page.locator(".transcript-scroll").first();
  await expect(scroll).toContainText("New schedule.");
  await expect
    .poll(() => scroll.evaluate((el) => el.scrollTop))
    .toBeGreaterThan(300);
  const reply = page.getByText("Sam will open the gate at nine.");
  await expect(reply).not.toBeInViewport();
  await expect(page.getByRole("button", { name: "Scroll to end" })).toHaveCount(
    0,
  );
  await expect(marker).toBeVisible();
  await scroll.evaluate((el) => {
    el.scrollTop = 0;
  });
  await expect(reply).toBeInViewport();
  await expect(marker).toHaveCount(0);
});

test("two panes showing the same chat share one marker even after reloading", async ({
  page,
}) => {
  await openSplit(page, { right: "legacy" });
  await start(page, "legacy");
  await page.getByRole("tab", { name: "Book club" }).click();
  await finish(page, "legacy", "Sam will open the gate at nine.");
  const markers = page.locator(".topic-tab-select .unread-dot");
  await expect(markers).toHaveCount(1);
  await expect(
    page.locator(".conversation-destination .unread-dot"),
  ).toHaveCount(1);
  await page.reload();
  await expect(markers).toHaveCount(1);
  await page.getByRole("tab").first().click();
  await expect(page.getByText("Sam will open the gate at nine.")).toHaveCount(
    2,
  );
  await expect(page.locator(".unread-dot")).toHaveCount(0);
});

test("an unfocused window keeps both a question and a reply unread until focus returns", async ({
  page,
}) => {
  await openSplit(page);
  await page.setViewportSize({ width: 1440, height: 540 });
  await page.evaluate(async () => {
    Object.defineProperty(document, "hasFocus", {
      configurable: true,
      value: () => false,
    });
    const native = Reflect.get(
      window,
      "__nativeConversationFixture",
    ) as NativeConversationFixture;
    await native.accept("garden", "legacy", "present", {
      version: 1,
      type: "presentQuestion",
      question: {
        id: "gate",
        prompt: "Who has a key?",
        suggestions: Array.from({ length: 6 }, (_, i) => ({
          id: String(i),
          label: `Contact volunteer number ${i + 1} and confirm when they can arrive.`,
        })),
      },
    });
  });
  await start(page, "report");
  await finish(page, "report", "Delivery is included.");
  const prompt = page.locator(".question-body .question-text");
  const dock = page.locator(".question-body .question-prompt");
  await expect(prompt).toBeVisible();
  await dock.evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await expect(prompt).not.toBeInViewport();
  await expect(page.getByText("Delivery is included.")).toBeInViewport();
  await expect(
    page.locator(".conversation-destination .unread-dot"),
  ).toHaveCount(2);
  await expect(page.locator(".topic-tab-select .unread-dot")).toHaveCount(1);
  await page.evaluate(() => {
    Reflect.deleteProperty(document, "hasFocus");
    window.dispatchEvent(new Event("focus"));
  });
  await expect(row(page, "Print quotes").locator(".unread-dot")).toHaveCount(0);
  await expect(row(page, "Garden day").locator(".unread-dot")).toBeVisible();
  await dock.evaluate((el) => {
    el.scrollTop = 0;
  });
  await expect(prompt).toBeInViewport();
  await expect(page.locator(".unread-dot")).toHaveCount(0);
});

test("a reply behind the tab overview waits for the dialog to close", async ({
  page,
}) => {
  await openSplit(page, { mobile: true });
  await start(page, "report");
  await page.locator(".mobile-tab-trigger").click();
  await expect(page.locator(".tab-sheet-select").first()).toBeVisible();
  await finish(page, "report", "Delivery is included.");
  await expect(page.locator(".tab-sheet-select .unread-dot")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(page.getByText("Delivery is included.")).toBeVisible();
  await expect(page.locator(".unread-dot")).toHaveCount(0);
});

test("a reply in a closed pane stays in the list without marking an unrelated tab", async ({
  page,
}) => {
  await openSplit(page);
  await start(page, "report");
  await page
    .locator(".pane-tile.active")
    .getByRole("button", { name: "Close pane", exact: true })
    .click();
  await expect(page.locator(".pane-tile:visible")).toHaveCount(1);
  await finish(page, "report", "Delivery is included.");
  const report = row(page, "Print quotes");
  await expect(report.locator(".unread-dot")).toBeVisible();
  await expect(page.locator(".topic-tab-select .unread-dot")).toHaveCount(0);
  await report.click();
  await expect(page.getByText("Delivery is included.")).toBeVisible();
  await expect(report.locator(".unread-dot")).toHaveCount(0);
});

test("a maximized pane leaves its sibling unread until the pane switcher reveals it", async ({
  page,
}) => {
  await openSplit(page);
  await start(page, "legacy");
  await page.locator(".pane-tile.active .pane-options-trigger").click();
  await page
    .getByRole("menuitem", { name: "Maximize pane", exact: true })
    .click();
  const switchPane = page.locator(".switch-pane");
  await expect(switchPane).toContainText("Print quotes");
  await finish(page, "legacy", "Sam will open the gate at nine.");
  const tab = page.getByRole("tab").first();
  await expect(tab).toHaveAccessibleDescription("Unread reply");
  await switchPane.click();
  const garden = page
    .locator(".maximized-pane-list button")
    .filter({ hasText: "Garden day" });
  await expect(garden.locator(".unread-dot")).toBeVisible();
  await garden.click();
  await expect(page.getByText("Sam will open the gate at nine.")).toBeVisible();
  await expect(tab.locator(".unread-dot")).toHaveCount(0);
});

test(
  "on a phone the tab overview and pager preserve the unread reply in the other pane",
  { tag: "@visual-mobile" },
  async ({ page, visual }) => {
    await openSplit(page, { mobile: true });
    const pager = page.locator(".pane-pager button");
    await expect(pager.last()).toHaveAttribute("aria-current", "true");
    await start(page, "report");
    await pager.last().press("ArrowLeft");
    await expect(pager.first()).toHaveAttribute("aria-current", "true");
    await finish(page, "report", "North Street Print is €6 cheaper.");
    const trigger = page.locator(".mobile-tab-trigger");
    await expect(trigger.locator(".unread-dot")).toBeVisible();
    await expect(pager.last()).toHaveAccessibleDescription("Unread reply");
    await expect(page.locator(".open-navigation")).toHaveAccessibleDescription(
      "Chats with unread replies",
    );
    await trigger.click();
    await expect(page.locator(".tab-sheet-select .unread-dot")).toHaveCount(1);
    await visual.capture("chat.unread-tabs");
    await page.keyboard.press("Escape");
    await pager.first().press("ArrowRight");
    await expect(
      page.getByText("North Street Print is €6 cheaper."),
    ).toBeVisible();
    await expect(page.locator(".unread-dot")).toHaveCount(0);
    await expect(
      page.locator(".open-navigation"),
    ).not.toHaveAccessibleDescription("Chats with unread replies");
  },
);
