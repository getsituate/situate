import { readFile } from "node:fs/promises";
import { initialFormats } from "@situate/localization";
import { expect, test, type Page } from "./test";
import {
  shellState,
  workspaceFixture,
  type NativeConversationFixture,
} from "./workspace-fixture";
import { expectDialogText, expectDialogTypography } from "./dialog-typography";
import type { PreviewRequest } from "../../src/plugins/check-renderer-client";
import type { PreviewBridge } from "../../src/plugins/preview-transport";

const developmentId = "44444444-4444-4444-8444-444444444444";
const assignment = "Create a reading list from my book notes.";
const source = "export default () => ({ tools: [] });";
const before = "1".repeat(40),
  after = "2".repeat(40),
  view = "3".repeat(40),
  shellBefore = "4".repeat(40),
  shellAfter = "5".repeat(40);
test.use({ localizationMode: "real" });
async function selectConversation(page: Page, title: string) {
  const choice = page.getByRole("button", { name: title, exact: true });
  await expect(page.locator(".topic-window")).toBeVisible({ timeout: 15_000 });
  const navigation = page.getByRole("button", {
    name: /^(Open navigation|Navigation öffnen)$/u,
  });
  if (!(await choice.isVisible()) && (await navigation.isVisible()))
    await navigation.click();
  await choice.click();
}
test(
  "shows the chat setup notice without a composer in plugin development",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1280, height: 850 });
    await workspaceFixture(page, shellState, {
      aiConnections: [],
      aiConversations: [
        {
          id: "legacy",
          title: "Reading notes",
          draft: "",
          messages: [{ role: "user", content: "Sort my notes.", timestamp: 1 }],
        },
        {
          id: developmentId,
          title: "Build a reading list",
          draft: "",
          development: { version: 2, originConversationId: "legacy" },
          messages: [{ role: "user", content: assignment, timestamp: 2 }],
        },
      ],
    });
    await page.goto("/");
    const noticeName = { name: "No AI access on this device", exact: true };
    const notice = page.getByRole("heading", noticeName);
    const composer = page.getByRole("textbox", {
      name: "Message",
      exact: true,
    });
    await expect(notice).toBeVisible();
    await expect(composer).toHaveCount(0);

    await selectConversation(page, "Build a reading list");
    const development = page.getByRole("region", {
      name: "Conversation",
      exact: true,
    });
    await expect(
      development.getByText(assignment, { exact: true }),
    ).toBeVisible();
    await expect(development.getByRole("heading", noticeName)).toBeVisible();
    await expect(composer).toHaveCount(0);
    await visual.capture("plugins.development.no-ai-access");

    await selectConversation(page, "Reading notes");
    await expect(
      page.getByText("Sort my notes.", { exact: true }),
    ).toBeVisible();
    await expect(notice).toBeVisible();
    await expect(composer).toHaveCount(0);
  },
);

async function openDevelopment(
  page: Page,
  errors: { source?: string; conversation?: string } = {},
  mobile = false,
) {
  const records = [
    {
      name: "edit_plugin_sources",
      args: {
        operation: "write",
        pluginId: "mail",
        path: "entry.js",
        text: source,
        expectedRevision: "source-before",
      },
      details: {
        change: {
          store: "plugin",
          pluginId: "mail",
          operation: "modified",
          before: { path: "entry.js", revision: before },
          after: { path: "entry.js", revision: after },
          attribution: "recorded",
        },
      },
    },
    {
      name: "edit_plugin_sources",
      args: {
        operation: "write",
        pluginId: "reading-list",
        path: "view.js",
        text: source,
        expectedRevision: null,
      },
      details: {
        change: {
          store: "plugin",
          pluginId: "reading-list",
          operation: "added",
          before: null,
          after: { path: "view.js", revision: view },
          attribution: "recorded",
        },
      },
    },
    {
      name: "write",
      args: {
        path: "notes/reading-list.md",
        text: "# Reading list\n\n- Example book\n",
        expectedRevision: "note-before",
      },
      details: {
        change: {
          path: "notes/reading-list.md",
          before: "# Reading list\n",
          after: "# Reading list\n\n- Example book\n",
          beforeRevision: "note-before",
          afterRevision: "note-after",
        },
      },
    },
    {
      name: "shell",
      args: { command: "rm notes/outdated.md" },
      details: {
        beforeHistoryRevision: shellBefore,
        afterHistoryRevision: shellAfter,
        attribution: "uncertainExternalChangesMayCoexist",
      },
    },
  ];
  const state = { ...shellState, mobile };
  await workspaceFixture(page, state, {
    aiConnection: { provider: "openai", endpoint: null },
    aiModel: "gpt-5.4",
    aiConversationTitle: "Reading notes",
    pluginSourceError: errors.source,
    aiConversationLoadErrors: errors.conversation
      ? { [developmentId]: errors.conversation }
      : undefined,
    changeRevisions: {
      [before]: {
        ".situate/plugins/mail/code/entry.js": "export default () => ({});",
      },
      [after]: { ".situate/plugins/mail/code/entry.js": source },
      [view]: { ".situate/plugins/reading-list/code/view.js": source },
      [shellBefore]: { "notes/outdated.md": "# Old note\n" },
      [shellAfter]: {},
    },
    changeLists: {
      [shellBefore]: {
        [shellAfter]: [{ path: "notes/outdated.md", operation: "deleted" }],
      },
    },
    aiConversations: [
      {
        id: developmentId,
        title: "Build a reading list",
        draft: assignment,
        development: {
          version: 2,
          originConversationId: "legacy",
          ...(errors.source ? { pluginId: "reading-list" } : {}),
        },
        messages: [
          {
            role: "user",
            content: "Prepare the connection and reading list.",
            timestamp: 1,
          },
        ],
        runtime: {
          draftAttachments: [],
          pending: [],
          runs: [
            {
              id: "finished-run",
              state: "completed",
              startedAt: 1,
              endedAt: 2,
              usage: [],
            },
          ],
          events: records.flatMap((record, index) => [
            {
              id: `edit-${index}`,
              runId: "finished-run",
              sequence: index * 2 + 1,
              type: "tool_intent",
              data: { name: record.name, args: record.args },
            },
            {
              id: `result-${index}`,
              runId: "finished-run",
              sequence: index * 2 + 2,
              type: "tool_execution_end",
              data: {
                toolCallId: `edit-${index}`,
                result: { content: [], details: record.details },
                isError: false,
              },
            },
          ]),
        },
      },
    ],
  });
  await page.goto("/");
  await selectConversation(page, "Build a reading list");
}
async function chatAction(page: Page, name: RegExp) {
  const trigger = page.getByRole("button", {
    name: /^(Chat actions|Chat-Aktionen)$/u,
  });
  await trigger.click();
  await page.getByRole("menuitem", { name }).click();
}
const requests = (page: Page) =>
  page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { request?: { operation?: string } };
      }[]
    ).filter(
      (call) =>
        call.command === "ai_begin" ||
        call.command === "ai_request" ||
        ["plugin_sources", "plugin_changes_check"].includes(call.command) ||
        (call.command === "workspace_file_tool" &&
          ["shell", "write", "edit"].includes(
            call.args.request?.operation ?? "",
          )) ||
        (call.command === "ai_conversation_action" &&
          ["submit", "enqueue"].includes(
            (call.args as { action?: { type: string } }).action?.type ?? "",
          )),
    ),
  );
for (const width of [1440, 1000, 700]) {
  test(
    `retained workspace development preserves chat and recorded Changes at ${width}px`,
    { tag: "@visual-desktop" },
    async ({ page, visual }) => {
      test.setTimeout(60_000);
      await page.setViewportSize({ width, height: 900 });
      await openDevelopment(page);
      const development = page.locator(".plugin-development");
      await expect(development).toBeVisible({ timeout: 15_000 });
      await expect(
        development.getByRole("button", {
          name: "Development data",
          exact: true,
        }),
      ).toHaveCount(0);
      const message = page.getByRole("textbox", {
        name: /^(Message|Nachricht)$/u,
      });
      await expect(message).toHaveValue(assignment);
      await expect(development.locator(".development-context")).toHaveCount(0);
      await visual.capture("plugins.development.chat");
      await development.locator(".development-help-trigger").click();
      const help = page.getByRole("dialog");
      await expect(help).toContainText(
        /compare files before and after edits|Dateien vor und nach der Bearbeitung zu vergleichen/u,
      );
      await expectDialogTypography(help);
      await expectDialogText(help.locator("h3"), "section");
      await visual.capture("plugins.development.help");
      await page.keyboard.press("Escape");
      await expect(help).toHaveCount(0);
      await chatAction(page, /^(Show changes|Änderungen anzeigen)$/u);
      const changes = development.locator(".development-changes");
      await expect(changes).toBeVisible();
      await expect(changes.locator(".file-row")).toHaveCount(4);
      await expect(changes.locator(".uncertain-mark")).toHaveCount(1);
      await expect(
        changes.locator('[role="tablist"],.code-browser'),
      ).toHaveCount(0);
      await page.mouse.move(1, 1);
      await expect(page.getByRole("tooltip")).toHaveCount(0);
      await visual.capture("plugins.development.changes");
      await changes
        .locator(".file-row")
        .filter({ hasText: "entry.js" })
        .click();
      await expect(changes.locator(".diff-lines")).toContainText(source);
      const headers = changes.getByRole("table").getByRole("columnheader");
      await expect(headers).toHaveCount(4);
      for (const [index, name] of [
        "Line before change",
        "Line after change",
        "Change",
        "Line text",
      ].entries()) {
        await expect(headers.nth(index)).toHaveAccessibleName(name);
      }
      await visual.capture("plugins.development.diff");
      if (width > 840) {
        await changes.locator(".inspection-header button").click();
        await expect(development.locator(".development-layout")).toHaveClass(
          /changes-expanded/u,
        );
        await page.mouse.move(1, 1);
        await visual.capture("plugins.development.diff-expanded");
        await changes.locator(".inspection-header button").click();
      }
      await chatAction(page, /^(Hide changes|Änderungen ausblenden)$/u);
      await expect(changes).not.toBeVisible();
      await expect(message).toHaveValue(assignment);
      await chatAction(page, /^(Show changes|Änderungen anzeigen)$/u);
      await expect(changes.locator(".diff-lines")).toContainText(source);
      await changes.locator(".detail-pane .back").click();
      await changes.getByRole("searchbox").fill("notes/");
      await changes
        .locator(".file-row")
        .filter({ hasText: "outdated.md" })
        .click();
      await expect(changes.locator(".diff-lines")).toContainText("# Old note");
      await expect(changes.locator(".change-notice")).toBeVisible();
      await visual.capture("plugins.development.observed-deletion");
      await changes.locator(".detail-pane .back").click();
      await changes
        .locator(".file-row")
        .filter({ hasText: "reading-list.md" })
        .click();
      await expect(changes.locator(".diff-lines")).toContainText(
        "# Reading list",
      );
      await expect(changes.locator(".diff-lines")).toContainText(
        "- Example book",
      );
      await expect(changes.locator("h1")).toHaveCount(0);
      await visual.capture("plugins.development.note-diff");
      await chatAction(page, /^(Hide changes|Änderungen ausblenden)$/u);
      await selectConversation(page, "Reading notes");
      await expect(development).toHaveCount(0);
      await expect(message).toHaveValue("");
      await page
        .getByRole("button", {
          name: /^(Back in this pane|In diesem Bereich zurück)$/u,
        })
        .click();
      await expect(message).toHaveValue(assignment);
      await chatAction(page, /^(Show changes|Änderungen anzeigen)$/u);
      await expect(
        page.locator(".development-changes .diff-lines"),
      ).toContainText("- Example book");
      expect(await requests(page)).toEqual([]);
      expect(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth,
        ),
      ).toBe(true);
    },
  );
}
for (const [language, labels] of [
  [
    "en",
    [
      "Chat actions",
      "Switch to plugin development",
      "Switch to chat",
      "Show changes",
    ],
  ],
  [
    "de",
    [
      "Chat-Aktionen",
      "Zur Plugin-Entwicklung wechseln",
      "Zum Chat wechseln",
      "Änderungen anzeigen",
    ],
  ],
] as const) {
  test(`chat actions are translated before first opening plugin development (${language})`, async ({
    page,
  }) => {
    const [actions, toDevelopment, toChat, showChanges] = labels;
    await workspaceFixture(page, shellState, {
      localization: {
        language,
        formats: initialFormats(language),
        writable: true,
      },
      aiConversations: [
        { id: developmentId, title: "Reading notes", draft: assignment },
      ],
    });
    await page.goto("/");
    await selectConversation(page, "Reading notes");
    const trigger = page.locator(
      '.regular-chat-actions button[aria-haspopup="menu"]',
    );
    await trigger.click();
    const menu = page.getByRole("menu");
    await expect(menu.getByRole("menuitem")).toHaveText([toDevelopment]);
    await expect(trigger).toHaveAccessibleName(actions);
    await menu
      .getByRole("menuitem", { name: toDevelopment, exact: true })
      .click();
    await page.getByRole("button", { name: actions, exact: true }).click();
    await expect(menu.getByRole("menuitem")).toHaveText([toChat, showChanges]);
  });
}

for (const mode of ["chat", "plugin development"]) {
  test(`a new ${mode} tab adopts its conversation title after returning to the workspace`, async ({
    page,
  }) => {
    await workspaceFixture(page, shellState, {
      aiConnection: { provider: "openai", endpoint: null, auth: "api_key" },
      aiModel: "gpt-4o-mini",
      aiConversationTitle: "Reading notes",
    });
    await page.goto("/");
    await page.getByRole("button", { name: "Workspace menu" }).click();
    await page
      .getByRole("menuitem", { name: "Create or open workspace…" })
      .click();
    await page
      .getByRole("button", { name: "Garden notes /Documents/Garden notes" })
      .click();

    const sidebar = page.getByRole("region", { name: "Conversations" });
    await sidebar
      .getByRole("button", { name: "New chat", exact: true })
      .click();
    const tab = page.getByRole("tab", { selected: true });
    await expect(tab).toHaveText("New chat");
    if (mode === "plugin development")
      await chatAction(page, /^Switch to plugin development$/u);
    const message = page.getByRole("textbox", { name: "Message", exact: true });
    await message.fill(assignment);
    await message.press("Enter");
    await expect(page.getByText("A streamed test response.")).toBeVisible();

    const title = "Reading list from book notes";
    await page.evaluate((title) => {
      const native = Reflect.get(
        window,
        "__nativeConversationFixture",
      ) as NativeConversationFixture;
      const { scope, conversation } = native.requests()[0]!;
      native.saveRecord(scope, {
        ...native.getRecord(scope, conversation),
        title,
      });
    }, title);
    await expect(
      sidebar.getByRole("button", { name: title, exact: true }),
    ).toBeVisible();
    await expect(tab).toHaveText(title);
  });
}

test("the chat menu switches modes without submitting or losing the draft and changes", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await openDevelopment(page);
  const message = page.getByRole("textbox", { name: "Message", exact: true });
  await expect(message).toHaveValue(assignment);
  await chatAction(page, /^Show changes$/u);
  await page
    .locator(".development-changes .file-row")
    .filter({ hasText: "entry.js" })
    .click();
  await expect(page.locator(".development-changes .diff-lines")).toContainText(
    source,
  );
  await chatAction(page, /^Switch to chat$/u);
  await expect(page.locator(".plugin-development")).toHaveCount(0);
  await expect(message).toHaveValue(assignment);
  await expect(
    page.getByRole("button", { name: "Chat actions", exact: true }),
  ).toBeFocused();
  const scroll = page.locator(".chat-pane .transcript-scroll");
  await expect(scroll).toHaveCSS("margin-block-start", "0px");
  await page.setViewportSize({ width: 450, height: 850 });
  const actions = page.getByRole("button", {
    name: "Chat actions",
    exact: true,
  });
  await expect
    .poll(
      async () =>
        (await scroll.boundingBox())!.y -
        (await actions.boundingBox())!.y -
        (await actions.boundingBox())!.height,
    )
    .toBeGreaterThanOrEqual(0);
  await page.setViewportSize({ width: 1440, height: 900 });
  await chatAction(page, /^Switch to plugin development$/u);
  await expect(page.locator(".development-mode-label")).toHaveText(
    "Plugin development",
  );
  await expect(page.locator(".development-changes .diff-lines")).toContainText(
    source,
  );
  await expect(message).toHaveValue(assignment);
  expect(await requests(page)).toEqual([]);
});

test("plugin development paints the bottom safe area without moving controls into it", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await openDevelopment(page, {}, true);
  await page.addStyleTag({
    content: ":root { --app-safe-area-bottom: 34px; }",
  });

  const chat = page.locator(".plugin-conversation");
  const changes = page.locator(".development-changes");
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  const bottom = (selector: string) =>
    page
      .locator(selector)
      .evaluate((element) => element.getBoundingClientRect().bottom);

  await expect(chat).toHaveCSS("padding-block-end", "34px");
  expect(await bottom(".plugin-conversation")).toBe(844);
  expect(
    await composer.evaluate((el) => el.getBoundingClientRect().bottom),
  ).toBeLessThanOrEqual(810);

  await chatAction(page, /^Show changes$/u);
  await expect(chat).toBeHidden();
  await expect(changes).toHaveCSS("padding-block-end", "34px");
  expect(await bottom(".development-changes")).toBe(844);

  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(chat).toBeVisible();
  expect(await bottom(".plugin-conversation")).toBe(900);
  expect(await bottom(".development-changes")).toBe(900);
  await chatAction(page, /^Hide changes$/u);
  await page.setViewportSize({ width: 390, height: 844 });

  await composer.focus();
  await page.evaluate(() => {
    const viewport = window.visualViewport!;
    Object.defineProperty(viewport, "height", {
      configurable: true,
      value: 564,
    });
    viewport.dispatchEvent(new Event("resize"));
  });
  await expect(chat).toHaveCSS("padding-block-end", "0px");
  expect(await bottom(".plugin-conversation")).toBe(564);
  await composer.blur();
  await page.evaluate(() => {
    const viewport = window.visualViewport!;
    Reflect.deleteProperty(viewport, "height");
    viewport.dispatchEvent(new Event("resize"));
  });
  await expect(chat).toHaveCSS("padding-block-end", "34px");
  expect(await bottom(".plugin-conversation")).toBe(844);

  await chatAction(page, /^Switch to chat$/u);
  await expect(chat).toHaveCount(0);
  await expect.poll(() => bottom(".chat-pane")).toBe(810);
});

test("plugin development help scrolls with the keyboard in a short window", async ({
  page,
}) => {
  await page.setViewportSize({ width: 500, height: 380 });
  await openDevelopment(page);
  const trigger = page.locator(".development-help-trigger");
  await trigger.focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog");
  const content = dialog.getByRole("region");
  const close = dialog.getByRole("button");
  await expect(close).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(content).toBeFocused();
  await page.keyboard.press("PageDown");
  await expect
    .poll(() => dialog.evaluate((el) => el.scrollTop))
    .toBeGreaterThan(0);
  await page.keyboard.press("Shift+Tab");
  await expect(close).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(trigger).toBeFocused();
});

test("plugin UI checks keep the development chat unobscured until they finish", async ({
  page,
}, testInfo) => {
  await openDevelopment(page);
  const message = page.getByRole("textbox", { name: /^(Message|Nachricht)$/u });
  await message.focus();
  const bounds = await message.boundingBox();
  expect(bounds).not.toBeNull();
  const point = {
    x: bounds!.x + bounds!.width / 2,
    y: bounds!.y + bounds!.height / 2,
  };
  const unobscured = () =>
    message.evaluate((element, point) => {
      const top = document.elementFromPoint(point.x, point.y);
      return top === element || element.contains(top);
    }, point);
  expect(await unobscured()).toBe(true);

  expect(
    await page.evaluate(() => window.__situatePreviewRequest),
  ).toBeUndefined();
  const renderer = await page.context().newPage();
  await renderer.setViewportSize({ width: 1024, height: 768 });
  const replies = new Map<string, { value?: unknown; error?: string }>();
  await renderer.exposeFunction(
    "recordPreviewReply",
    (reply: { requestId: string; value?: unknown; error?: string }) => {
      replies.set(reply.requestId, reply);
    },
  );
  await renderer.addInitScript(() => {
    Reflect.set(window, "__SITUATE_EXECUTOR__", {
      send: (reply: unknown) =>
        Reflect.get(window, "recordPreviewReply")(reply),
    });
  });
  await renderer.route("**/plugin-preview-fixture", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: '<!doctype html><html><head><meta charset="utf-8"></head><body><script type="module" src="/dist/plugin-check-renderer.js"></script></body></html>',
    }),
  );
  await renderer.route("**/dist/plugin-check-renderer.js", async (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: await readFile(
        new URL("../../dist/plugin-check-renderer.js", import.meta.url),
        "utf8",
      ),
    }),
  );
  await renderer.goto(new URL("/plugin-preview-fixture", page.url()).href);
  await renderer.waitForFunction(
    () => Reflect.get(window, "__SITUATE_EXECUTOR__").receive,
  );
  let sequence = 0;
  async function send(
    operation: PreviewRequest["operation"],
    args: PreviewRequest["args"] = {},
  ) {
    const requestId = `preview-${++sequence}`;
    await renderer.evaluate(
      (request) => {
        const { __SITUATE_EXECUTOR__: bridge } = window as unknown as {
          __SITUATE_EXECUTOR__: PreviewBridge;
        };
        bridge.receive!({ type: "request", request });
      },
      {
        generation: 1,
        invocationId: "ui-check",
        requestId,
        operation,
        args,
      },
    );
    await expect.poll(() => replies.has(requestId)).toBe(true);
    const reply = replies.get(requestId)!;
    expect(reply.error).toBeUndefined();
    return reply.value;
  }
  await send("previewOpen", {
    viewId: "counter:main",
    source: {
      manifest: {
        schemaVersion: 3,
        id: "counter",
        name: "Counter",
        description: "Synthetic counter",
        skills: [],
        uiEntry: "view.js",
      },
      serviceEntry: null,
      uiEntry: `export default ({ vue: { h, ref } }) => ({ views: [{
        id: "counter:main", title: () => "Counter", icon: "folder",
        component: { setup() {
          const count = ref(0);
          return () => h("div", { "data-localization-content": "external" }, [
            h("button", { onClick: () => count.value++ }, "Increment"),
            h("output", String(count.value)),
          ]);
        } },
      }] });`,
      modules: {},
      skills: [],
    },
  });
  let during: boolean;
  try {
    expect(
      await send("previewStep", { action: "read", selector: "output" }),
    ).toBe("0");
    await send("previewStep", { action: "click", selector: "button" });
    expect(
      await send("previewStep", { action: "read", selector: "output" }),
    ).toBe("1");
    during = await unobscured();
    await testInfo.attach("plugin-check-open", {
      body: await page.screenshot(),
      contentType: "image/png",
    });
  } finally {
    try {
      await send("previewClose");
    } finally {
      await renderer.close();
    }
  }
  await expect(page.locator("[data-plugin-preview]")).toHaveCount(0);
  await expect(message).toHaveValue(assignment);
  await expect(message).toBeFocused();
  expect(await unobscured()).toBe(true);
  expect(
    during,
    "The development chat must remain unobscured during UI checks",
  ).toBe(true);
});

test("unavailable plugin sources do not block history or conversation navigation", async ({
  page,
}) => {
  await page.setViewportSize({ width: 700, height: 900 });
  await openDevelopment(page, {
    source: "native.plugins.unavailable",
  });
  const message = page.getByRole("textbox", { name: /^(Message|Nachricht)$/u });
  await expect(message).toHaveValue(assignment);
  await expect(message).toBeEnabled();
  expect(
    await page.evaluate(async () => {
      try {
        await Reflect.get(window, "__TAURI_INTERNALS__").invoke(
          "plugins_source",
          {
            scope: "garden",
            request: { operation: "files", pluginId: "reading-list" },
          },
        );
        return null;
      } catch (error) {
        return error;
      }
    }),
  ).toBe("native.plugins.unavailable");
  await expect(
    page.getByText("Prepare the connection and reading list.", { exact: true }),
  ).toBeVisible();
  await expect(page.locator(".situate-error-screen")).toHaveCount(0);
  await selectConversation(page, "Reading notes");
  await expect(message).toHaveValue("");
  await selectConversation(page, "Build a reading list");
  await expect(message).toHaveValue(assignment);
  await expect(page.locator(".situate-error-screen")).toHaveCount(0);
  expect(await requests(page)).toEqual([]);
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "__ipcCalls") as { command: string }[]).some(
        (call) => call.command === "plugin_development_status",
      ),
    ),
  ).toBe(false);
});
test("a narrow conversation load error retains access to conversation navigation", async ({
  page,
}) => {
  await page.setViewportSize({ width: 700, height: 900 });
  await openDevelopment(page, {
    conversation: "native.ai.conversation.versionInvalid",
  });
  await expect(
    page.getByRole("dialog", { name: "Oops. Something went wrong." }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Dismiss", exact: true }).click();
  const error = page.locator(".chat-pane .situate-error-screen");
  await expect(error).toBeVisible();
  await selectConversation(page, "Reading notes");
  await expect(error).toHaveCount(0);
  await selectConversation(page, "Build a reading list");
  await expect(error).toBeVisible();
  expect(await requests(page)).toEqual([]);
});
test(
  "conversation loading failure shows a safe error and retains conversation navigation",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await openDevelopment(page, {
      conversation: "native.ai.conversation.versionInvalid",
    });
    await expect(
      page.getByRole("dialog", { name: "Oops. Something went wrong." }),
    ).toBeVisible();
    await page.getByRole("button", { name: "Dismiss", exact: true }).click();
    const error = page.locator(".chat-pane .situate-error-screen");
    await expect(error.getByRole("alert")).toHaveText(
      /^(The saved conversation is invalid or uses an unsupported version\. Keep the original file and check workspace storage\.|Die gespeicherte Unterhaltung ist ungültig oder verwendet eine nicht unterstützte Version\. Bewahre die Originaldatei auf und prüfe den Speicher des Arbeitsbereichs\.)$/u,
    );
    await expect(
      error.getByRole("button", { name: "Report a problem", exact: true }),
    ).toBeVisible();
    await visual.capture("chat.load-error");
    await selectConversation(page, "Reading notes");
    await expect(error).toHaveCount(0);
    await selectConversation(page, "Build a reading list");
    await expect(error).toBeVisible();
    expect(await requests(page)).toEqual([]);
  },
);
