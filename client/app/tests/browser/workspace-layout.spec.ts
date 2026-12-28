import { chooseSelect } from "./select";
import { expect, test, type Locator, type Page } from "./test";
import {
  emptyLayout,
  reduceLayout,
  type LayoutState,
  type LayoutIntent,
} from "../../src/layout/model";
import type { AttachmentRef } from "../../src/ai/queue-runtime";
import { filesFixture } from "./files-fixture";
import {
  shellState,
  workspaceFixture,
  nativeRequests,
  type NativeConversationFixture,
} from "./workspace-fixture";

test.use({ localizationMode: "real" });

type Document = { version: 1; layout: LayoutState; pinnedViews: string[] };
async function layoutSaveClock(page: Page, visualEnabled: boolean) {
  // Visual checkpoints own their clock. Only advance the save timer in functional runs.
  if (visualEnabled) return async () => {};
  await page.clock.install();
  return () => page.clock.fastForward(1000);
}

async function stored(page: Page): Promise<Document | null> {
  return page.evaluate(
    async () =>
      (await window.__layoutTest.stored("garden")).data as Document | null,
  );
}
async function navigation(page: Page) {
  const sidebar = page.getByRole("navigation", {
    name: "Workspace navigation",
    exact: true,
  });
  const open = page.getByRole("button", {
    name: "Open navigation",
    exact: true,
  });
  await expect
    .poll(async () => (await sidebar.isVisible()) || (await open.isVisible()))
    .toBe(true);
  if (!(await sidebar.isVisible())) await open.click();
  return sidebar;
}
async function newTab(page: Page) {
  const create = page
    .locator(".tab-header")
    .getByRole("button", { name: "New tab", exact: true });
  if (await create.isVisible()) await create.click();
  else {
    await page.locator(".tab-header .tab-actions-trigger").click();
    await page.getByRole("menuitem", { name: "New tab", exact: true }).click();
  }
}
async function paneOptions(page: Page) {
  const trigger = page.locator(
    [
      ".surface-pane-actions .pane-options-trigger",
      ".mobile-pane-header > [aria-haspopup='menu']",
      ".maximized-pane-toolbar .pane-options-trigger",
      ".pane-tile.active .pane-options-trigger",
    ].join(", "),
  );
  if (await trigger.isVisible()) await trigger.click();
  else {
    await page.locator(".tab-header .tab-actions-trigger").click();
    await page
      .getByRole("menuitem", { name: "Pane layout", exact: true })
      .click();
  }
  return page.getByRole("menu", { name: "Pane layout", exact: true });
}
test("arranging panes and switching tabs keeps the plugin view and its local input", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 920 });
  const manifest = {
    schemaVersion: 3,
    id: "garden-view",
    name: "Garden notes",
    description: "Notes for a garden project.",
    uiEntry: "ui.js",
    skills: [],
  };
  await workspaceFixture(page, shellState, {
    installedPlugins: [
      { id: manifest.id, enabled: true, error: null, manifest },
    ],
    pluginSources: {
      [manifest.id]: {
        manifest,
        serviceEntry: null,
        skills: [],
        uiEntry: `export default ({ vue }) => {
          let mounts = 0;
          return { views: [{
            id: 'garden-view:notes', title: () => 'Garden notes', icon: 'notes',
            component: vue.defineComponent({
              setup() {
                const mount = vue.ref(0);
                vue.onMounted(() => { mount.value = ++mounts; });
                return () => vue.h('input', { 'data-mount': mount.value });
              },
            }),
          }] };
        };`,
      },
    },
  });
  await page.goto("/");
  const sidebar = await navigation(page);
  await sidebar.getByRole("button", { name: "More", exact: true }).click();
  await sidebar
    .getByRole("button", { name: "Garden notes", exact: true })
    .click();
  await sidebar.getByRole("button", { name: "Less", exact: true }).click();

  async function act(label: string) {
    const options = await paneOptions(page);
    await options.getByRole("menuitem", { name: label, exact: true }).click();
  }
  const note = page.locator("input[data-mount]");
  const text = "Plant the tomatoes on Saturday";
  async function expectRetained() {
    await expect(note).toBeVisible();
    await expect(note).toHaveAttribute("data-mount", "1");
    await expect(note).toHaveValue(text);
  }

  await expect(note).toHaveAttribute("data-mount", "1");
  await note.fill(text);
  await act("Add pane to the right");
  await expectRetained();

  await note.focus();
  await act("Add pane below");
  await expectRetained();
  await page
    .locator(".pane-tile.active")
    .getByRole("button", { name: "Close pane", exact: true })
    .click();
  await expectRetained();

  await note.focus();
  await act("Move pane");
  const move = page.getByRole("dialog", { name: "Move pane", exact: true });
  await chooseSelect(move.getByLabel("Position", { exact: true }), "bottom");
  await move.getByRole("button", { name: "Move", exact: true }).click();
  await expectRetained();

  await act("Maximize pane");
  await expectRetained();
  await page.getByRole("button", { name: "Restore arrangement" }).click();
  await expectRetained();

  await page.setViewportSize({ width: 600, height: 920 });
  const currentPane = page.locator('.pane-pager [aria-current="true"]');
  await expect(currentPane).toBeVisible();
  await expectRetained();
  await currentPane.press("ArrowLeft");
  await expect(note).toBeAttached();
  await expect(page.getByRole("textbox").and(note)).toHaveCount(0);
  await currentPane.press("ArrowRight");
  await expectRetained();
  await page.setViewportSize({ width: 1440, height: 920 });
  await expectRetained();

  const sibling = page.locator(".pane-tile").filter({
    has: page.locator(".view-chooser"),
  });
  await sibling
    .getByRole("button", { name: "Close pane", exact: true })
    .click();
  await expectRetained();

  await newTab(page);
  await expect(note).toBeAttached();
  await expect(note).toBeHidden();
  await expect(page.getByRole("textbox").and(note)).toHaveCount(0);
  await page.getByRole("tab", { name: "Garden notes", exact: true }).click();
  await expectRetained();
  await act("Close pane");
  await expect(note).not.toBeAttached();
});

test.describe("an open folding display", () => {
  test.use({ hasTouch: true });

  test("tab, pane and workspace menus open from the raised controls", async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 951, height: 669 });
    let sequence = 0;
    const layout = reduceLayout(
      emptyLayout(),
      { type: "new-tab" },
      () => `new-${++sequence}`,
    );
    await workspaceFixture(
      page,
      { ...shellState, mobile: true },
      {
        layout: {
          records: {
            garden: {
              revision: "single",
              data: { version: 1, pinnedViews: [], layout },
            },
          },
        },
      },
    );
    await page.goto("/");
    await page.evaluate(() => {
      const root = document.documentElement;
      root.style.setProperty("--app-safe-area-top", "82px");
      root.style.setProperty("--app-safe-area-bottom", "34px");
      root.dataset.displayDivision = "flat";
    });
    const workarea = page.locator(".topic-workarea");
    await expect.poll(async () => (await workarea.boundingBox())?.y).toBe(138);
    await page.addStyleTag({
      content:
        "html .situate-popover { --situate-popup-safe-top: 82px; --situate-popup-safe-bottom: 34px; }",
    });
    await page.evaluate(() => {
      document.documentElement.dataset.displayBar = "951:16:807:20";
    });
    await expect.poll(async () => (await workarea.boundingBox())?.y).toBe(82);
    await expect(
      page.locator(".tab-header .pane-options-trigger"),
    ).toBeVisible();
    const controls = await page
      .locator(".tab-header button:visible")
      .evaluateAll((buttons) =>
        buttons.map((button) => button.getBoundingClientRect().toJSON()),
      );
    for (const rect of controls) {
      expect(rect.left).toBeGreaterThanOrEqual(16);
      expect(rect.right).toBeLessThanOrEqual(807);
      expect(rect.top).toBeGreaterThanOrEqual(20);
      expect(rect.bottom).toBeLessThanOrEqual(82);
    }
    expect((await workarea.boundingBox())!.width).toBe(951);
    await page.screenshot({ path: info.outputPath("new-tab.png") });
    const menu = page.getByRole("menu");
    async function openMenu(trigger: Locator) {
      await trigger.tap();
      await expect(menu).toBeVisible();
      const box = (await menu.boundingBox())!;
      expect(box.y).toBeGreaterThanOrEqual(90);
      expect(box.y + box.height).toBeLessThanOrEqual(627);
    }
    const actions = page.locator(".tab-header .tab-actions-trigger");
    await openMenu(actions);
    await expect(
      menu.getByRole("menuitem", { name: "Rename", exact: true }),
    ).toBeVisible();
    await actions.tap();
    await expect(menu).toBeHidden();

    await page.locator(".tab-header .open-navigation").tap();
    const drawer = page.locator(".navigation-drawer");
    const workspace = drawer.locator(".workspace-menu");
    const close = drawer.getByRole("button", { name: "Close navigation" });
    await expect(workspace).toBeVisible();
    for (const control of [workspace, close]) {
      const box = (await control.boundingBox())!;
      expect(box.x).toBeGreaterThanOrEqual(16);
      expect(box.y).toBeGreaterThanOrEqual(20);
      expect(box.y + box.height).toBeLessThanOrEqual(82);
    }
    await page.screenshot({ path: info.outputPath("navigation.png") });
    await openMenu(workspace);
    await workspace.tap();
    await expect(menu).toBeHidden();
    await page.evaluate(() => {
      document.documentElement.dataset.displayBar = "951:144:935:20";
    });
    await expect
      .poll(async () => (await workspace.boundingBox())?.y)
      .toBeGreaterThanOrEqual(82);
    await close.tap();
    await page.evaluate(() => {
      document.documentElement.dataset.displayBar = "951:16:807:20";
    });
    await openMenu(page.locator(".tab-header .pane-options-trigger"));
    await menu.getByRole("menuitem", { name: "Add pane to the right" }).tap();
    await expect(page.locator(".pane-tile:visible")).toHaveCount(2);
  });
});

test("a folding display fits stacked panes against the same bottom inset in both modes", async ({
  page,
}) => {
  let sequence = 0;
  const id = () => `stack-${++sequence}`;
  const start = reduceLayout(emptyLayout(), { type: "new-tab" }, id);
  const tab = start.tabs[0]!;
  const layout = reduceLayout(
    start,
    {
      type: "split",
      tabId: tab.id,
      paneId: tab.activePaneId,
      edge: "bottom",
      target: { kind: "view", viewId: "files" },
    },
    id,
  );
  await page.setViewportSize({ width: 867, height: 635 });
  await filesFixture(page, {
    mobile: true,
    layout: {
      records: {
        garden: {
          revision: "stacked",
          data: { version: 1, pinnedViews: [], layout },
        },
      },
    },
  });
  await page.goto("/");
  await page.addStyleTag({
    content: ":root { --app-safe-area-bottom: 34px; }",
  });
  await page.evaluate(() => {
    document.documentElement.dataset.displayDivision = "";
  });
  await expect(page.locator(".files-pane:visible")).toHaveCount(1);
  await expect(page.locator(".pager-position")).toBeVisible();
  await page.evaluate(() => {
    document.documentElement.dataset.displayDivision = "flat";
  });
  const panes = page.locator(".pane-tile:visible");
  await expect(panes).toHaveCount(2);
  await page.setViewportSize({ width: 867, height: 587 });
  await expect(panes).toHaveCount(1);
  const tiledAgain = await page.evaluate(async () => {
    for (let frame = 0; frame < 8; frame++) {
      await new Promise(requestAnimationFrame);
      if (document.querySelector(".layout-divider")) return true;
    }
    return false;
  });
  expect(tiledAgain).toBe(false);
  await page.setViewportSize({ width: 867, height: 635 });
  await expect(panes).toHaveCount(2);
});

test("a folding display reveals the saved panes and keeps the selected chat draft", async ({
  page,
}, info) => {
  let sequence = 0;
  const id = () => `duo-${++sequence}`;
  const start = reduceLayout(
    emptyLayout(),
    { type: "open", target: { kind: "view", viewId: "files" } },
    id,
  );
  const tab = start.tabs[0]!;
  const layout = reduceLayout(
    start,
    {
      type: "split",
      tabId: tab.id,
      paneId: tab.activePaneId,
      edge: "right",
      target: { kind: "conversation", conversationId: "legacy" },
    },
    id,
  );
  await page.setViewportSize({ width: 867, height: 635 });
  await workspaceFixture(
    page,
    { ...shellState, mobile: true },
    {
      aiConversations: [{ id: "legacy", title: "Garden plans", draft: "" }],
      layout: {
        records: {
          garden: {
            revision: "saved",
            data: { version: 1, pinnedViews: [], layout },
          },
        },
      },
    },
  );
  await page.goto("/");
  const visible = page.locator(".pane-tile:visible");
  const field = page.locator(".chat-composer textarea:visible");
  const display = (value: string) =>
    page.evaluate((value) => {
      document.documentElement.dataset.displayDivision = value;
    }, value);
  await expect(visible).toHaveCount(1);
  await page.setViewportSize({ width: 382, height: 644 });
  await display("");
  await field.fill("Friday morning");
  await field.evaluate((input: HTMLTextAreaElement) =>
    input.setSelectionRange(0, 6),
  );
  await page.setViewportSize({ width: 867, height: 635 });
  await display("flat");
  await expect(visible).toHaveCount(2);
  await expect(field).toBeFocused();
  await expect(page.locator(".layout-divider")).toBeVisible();

  await page.setViewportSize({ width: 951, height: 635 });
  const header = page.locator(".tab-header");
  const workarea = page.locator(".topic-workarea");
  await page.evaluate(() =>
    document.documentElement.style.setProperty("--app-safe-area-top", "82px"),
  );
  await expect.poll(async () => (await header.boundingBox())!.y).toBe(82);
  const original = (await workarea.boundingBox())!;
  const bar = (value: string) =>
    page.evaluate((value) => {
      document.documentElement.dataset.displayBar = value;
    }, value);
  await bar("951:16:807:20");
  await expect.poll(async () => (await workarea.boundingBox())!.y).toBe(82);
  const raised = (await workarea.boundingBox())!;
  expect(raised.width).toBe(original.width);
  expect(raised.height - original.height).toBe(56);
  const actions = (await header.locator(".tab-actions-trigger").boundingBox())!;
  expect(actions.x + actions.width).toBeLessThanOrEqual(807);
  expect(actions.y).toBeLessThan(82);
  await expect(field).toBeFocused();
  await page.screenshot({ path: info.outputPath("status-corner.png") });
  await display("x:455.5:495.5");
  await expect(page.locator(".layout-divider")).toHaveCount(0);
  expect((await header.boundingBox())!.y).toBe(26);
  expect((await visible.last().boundingBox())!.x).toBeCloseTo(495.5, 0);
  await bar("");
  await expect
    .poll(async () => (await workarea.boundingBox())!.y)
    .toBe(original.y);
  await page.evaluate(() =>
    document.documentElement.style.removeProperty("--app-safe-area-top"),
  );
  await page.setViewportSize({ width: 867, height: 635 });
  await expect(page.locator(".layout-divider")).toHaveCount(0);
  const left = (await visible.first().boundingBox())!;
  expect(left.x + left.width).toBeCloseTo(455.5, 0);
  expect((await visible.last().boundingBox())!.x).toBeCloseTo(495.5, 0);
  await page.screenshot({ path: info.outputPath("book.png") });
  await page.setViewportSize({ width: 469, height: 635 });
  const switchSide = (left: boolean) =>
    page.evaluate((left) => {
      const shell = document.querySelector<HTMLElement>(".app-shell")!;
      shell.style.paddingLeft = left ? "84px" : "0px";
      shell.style.paddingRight = left ? "0px" : "84px";
      document.documentElement.dataset.displayDivision = left
        ? "x:455.5:495.5"
        : "x:-26.5:13.5";
    }, left);
  await switchSide(true);
  await expect(visible).toHaveCount(1);
  await expect
    .poll(async () => (await visible.boundingBox())!.width)
    .toBeCloseTo(371.5, 0);
  await switchSide(false);
  await expect(visible).toHaveCount(1);
  await expect
    .poll(async () => (await visible.boundingBox())!.x)
    .toBeCloseTo(13.5, 0);
  await switchSide(true);
  await expect
    .poll(async () => (await visible.boundingBox())!.width)
    .toBeCloseTo(371.5, 0);
  await page.locator(".app-shell").evaluate((shell: HTMLElement) => {
    shell.style.removeProperty("padding-left");
    shell.style.removeProperty("padding-right");
  });
  await page.setViewportSize({ width: 385, height: 635 });
  await display("");
  await expect(page.locator(".pager-track.pair")).toBeVisible();
  await expect(field).toBeFocused();
  await page.keyboard.type("Saturday");
  await expect(field).toHaveValue("Saturday morning");
  await page.screenshot({ path: info.outputPath("closed.png") });
  await page.setViewportSize({ width: 867, height: 635 });
  await display("flat");
  await expect(visible).toHaveCount(2);
  await expect(field).toHaveValue("Saturday morning");
  expect((await stored(page))!.layout.tabs[0]!.layout).toEqual(
    layout.tabs[0]!.layout,
  );
});

test("dismissing a text attachment preview keeps the chat pane active", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  let sequence = 0;
  const nextId = () => `pane-preview-${++sequence}`;
  const initial = reduceLayout(
    emptyLayout(),
    { type: "open", target: { kind: "view", viewId: "settings" } },
    nextId,
  );
  const tab = initial.tabs[0]!;
  const layout = reduceLayout(
    initial,
    {
      type: "split",
      tabId: tab.id,
      paneId: tab.activePaneId,
      edge: "right",
      target: { kind: "conversation", conversationId: "legacy" },
    },
    nextId,
  );
  await workspaceFixture(page, shellState, {
    aiConversations: [{ id: "legacy", title: "Garden plans", draft: "" }],
    layout: {
      records: {
        garden: {
          revision: "saved",
          data: { version: 1, pinnedViews: [], layout },
        },
      },
    },
  });
  await page.goto("/");
  const otherTitle = page.locator(
    `[data-pane="${tab.activePaneId}"] .pane-title`,
  );
  await expect(otherTitle).toBeVisible();
  await page.evaluate(async () => {
    const invoke = Reflect.get(window, "__TAURI_INTERNALS__").invoke;
    const attachment: AttachmentRef = await invoke("ai_attachment_put", {
      name: "Garden note",
      mimeType: "text/plain",
      bytes: [...new TextEncoder().encode("Plant the tomatoes.")],
    });
    const native = Reflect.get(
      window,
      "__nativeConversationFixture",
    ) as NativeConversationFixture;
    const record = native.getRecord("garden", "legacy");
    native.saveRecord("garden", {
      ...record,
      runtime: {
        events: [],
        pending: [],
        runs: [],
        ...record.runtime,
        draftAttachments: [attachment],
      },
    });
  });
  const preview = page.getByRole("button", {
    name: "Garden note",
    exact: true,
  });
  await expect(preview).toBeVisible();
  const chatPane = page.locator(".pane-tile").filter({ has: preview });
  await otherTitle.focus();
  await chatPane.dispatchEvent("pointerdown", { button: 0 });
  await expect(chatPane).toHaveClass(/active/);
  await expect(otherTitle).toBeFocused();

  await preview.evaluate((button: HTMLButtonElement) => button.click());
  const dialog = page.getByRole("dialog", { name: "Garden note", exact: true });
  await expect(dialog).toContainText("Plant the tomatoes.");
  await dialog.getByRole("button", { name: "Dismiss", exact: true }).click();
  await expect(chatPane).toHaveClass(/active/);
  await expect(preview).toBeFocused();
});

test("settings and plugins open in the chosen pane without replacing another pane @visual-desktop", async ({
  page,
  visual,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  let sequence = 0;
  const nextId = () => `management-${++sequence}`;
  let layout = reduceLayout(emptyLayout(), { type: "new-tab" }, nextId);
  const tab = layout.tabs[0]!;
  layout = reduceLayout(
    layout,
    {
      type: "split",
      tabId: tab.id,
      paneId: tab.activePaneId,
      edge: "right",
    },
    nextId,
  );
  layout = reduceLayout(
    layout,
    {
      type: "open",
      target: { kind: "view", viewId: "settings" },
      destination: { tabId: tab.id, paneId: tab.activePaneId },
    },
    nextId,
  );
  await workspaceFixture(page, shellState, {
    layout: {
      records: {
        garden: {
          revision: "management-layout",
          data: { version: 1, layout, pinnedViews: [] },
        },
      },
    },
  });
  await page.goto("/");
  const settingsPane = page.locator(`[data-pane="${tab.activePaneId}"]`);
  const otherPane = page
    .locator(".pane-tile")
    .filter({ has: page.locator(".view-chooser") });
  const otherPaneId = await otherPane.getAttribute("data-pane");
  const destination = page.locator(`[data-pane="${otherPaneId}"]`);
  await destination
    .getByRole("button", { name: "All views", exact: true })
    .click();
  await destination
    .getByRole("button", { name: "Settings", exact: true })
    .click();
  await expect(
    settingsPane.getByRole("heading", { name: "Settings", exact: true }),
  ).toBeVisible();
  await destination
    .getByRole("button", { name: "Language & formats", exact: true })
    .click();
  const language = destination.getByLabel("Interface language", {
    exact: true,
  });
  await expect(language).toBeVisible();
  const languageId = await language.getAttribute("id");
  await expect(page.locator(`[id="${languageId}"]`)).toHaveCount(1);
  await destination
    .getByRole("button", { name: "All settings", exact: true })
    .click();
  await destination
    .getByRole("button", { name: "Plugins", exact: true })
    .click();
  await expect(
    destination.getByRole("heading", { name: "Plugins", exact: true }),
  ).toBeVisible();
  await expect(
    settingsPane.getByRole("heading", { name: "Settings", exact: true }),
  ).toBeVisible();
  await visual.capture("layout.management-split");
  await destination
    .getByRole("button", { name: "Back in this pane", exact: true })
    .click();
  await expect(
    destination.getByRole("heading", { name: "Settings", exact: true }),
  ).toBeVisible();
  await expect(page.getByRole("tab")).toHaveCount(1);
});

for (const width of [1440, 390]) {
  test(
    `layout capacity errors appear only after an opening attempt at ${width}px`,
    { tag: width < 600 ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual }) => {
      await page.setViewportSize({ width, height: 920 });
      let layout = emptyLayout();
      let sequence = 0;
      const send = (intent: LayoutIntent) => {
        layout = reduceLayout(layout, intent, () => `capacity-${++sequence}`);
      };
      send({ type: "new-tab" });
      const tab = layout.tabs[0]!;
      for (let index = 0; index < 5; index++)
        send({
          type: "split",
          tabId: tab.id,
          paneId: layout.tabs[0]!.panes[index % 2]!.id,
          edge: index === 0 || index > 2 ? "right" : "bottom",
        });
      for (let index = 1; index < 20; index++) send({ type: "new-tab" });
      send({ type: "close-tab", tabId: layout.activeTabId! });
      send({ type: "new-tab" });
      send({ type: "select-tab", tabId: tab.id });
      const initial: Document = { version: 1, layout, pinnedViews: [] };
      await workspaceFixture(page, shellState, {
        layout: {
          records: { garden: { revision: "capacity-layout", data: initial } },
        },
      });
      await page.goto("/");
      await expect(page.locator(".topic-window")).toBeVisible();
      const error = page.getByRole("dialog", {
        name: "Action could not be completed",
        exact: true,
      });
      const dismiss = error.getByRole("button", {
        name: "Dismiss",
        exact: true,
      });
      await expect(error).not.toBeVisible();
      await expect(page.locator(".layout-limit, .limit-help")).toHaveCount(0);
      const options = await paneOptions(page);
      await expect(options.getByText(/Up to 6 panes/)).toHaveCount(0);
      await visual.capture("layout.capacity.pane-options");
      const split = options.getByRole("menuitem", {
        name: "Add pane to the right",
        exact: true,
      });
      await expect(split).toBeEnabled();
      await split.click();
      await expect(error).toContainText("Up to 6 panes can be open in a tab.");
      await expect(dismiss).toBeFocused();
      await visual.capture("layout.capacity.pane-rejected");
      await page.keyboard.press("Escape");
      await expect(error).not.toBeVisible();
      await expect(options).not.toBeVisible();
      const trigger = page.locator(
        width < 600
          ? ".mobile-pane-header > [aria-haspopup='menu']"
          : ".pane-tile.active .pane-options-trigger",
      );
      await expect(trigger).toBeFocused();
      await (
        await paneOptions(page)
      )
        .getByRole("menuitem", { name: "Add pane below", exact: true })
        .click();
      await expect(error).toBeVisible();
      await dismiss.click();

      await newTab(page);
      await expect(error).toContainText("Up to 20 tabs can be open.");
      await expect(dismiss).toBeFocused();
      await visual.capture("layout.capacity.tab-rejected");
      await dismiss.click();
      await expect
        .poll(() =>
          page
            .locator(".tab-header")
            .evaluate((header) => header.contains(document.activeElement)),
        )
        .toBe(true);
      await page.locator(".tab-header .tab-actions-trigger").click();
      const reopen = page.getByRole("menuitem", {
        name: "Reopen closed tab",
        exact: true,
      });
      await expect(reopen).toBeEnabled();
      await reopen.click();
      await expect(error).toContainText("Up to 20 tabs can be open.");
      await visual.capture("layout.capacity.reopen-rejected");
      await dismiss.click();
      if (width < 600) {
        await page.locator(".mobile-tab-trigger").click();
        const overview = page.getByRole("dialog", {
          name: "All tabs",
          exact: true,
        });
        await overview
          .getByRole("button", { name: "New tab", exact: true })
          .click();
        await expect(error).toContainText("Up to 20 tabs can be open.");
        await visual.capture("layout.capacity.overview-rejected");
        await dismiss.click();
        await expect(overview).toBeVisible();
        await overview
          .getByRole("button", { name: "Reopen closed tab", exact: true })
          .click();
        await expect(error).toBeVisible();
        await dismiss.click();
      }
      expect(await stored(page)).toEqual(initial);
    },
  );
}

test("new chat views leave no conversation or persisted draft before sending", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 920 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await expect(page.locator(".topic-window")).toBeVisible();
  for (let index = 0; index < 3; index++) {
    await (
      await navigation(page)
    )
      .getByLabel("New chat", { exact: true })
      .click();
    await page
      .getByRole("textbox", { name: "Message", exact: true })
      .fill(`Unsent thought ${index}`);
  }
  await (
    await navigation(page)
  )
    .getByRole("button", { name: "Files", exact: true })
    .click();
  await expect(page.locator(".chat-pane")).toHaveCount(0);
  await expect
    .poll(async () => JSON.stringify(await stored(page)))
    .not.toContain("new-conversation");
  const calls = await page.evaluate(
    () =>
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { record?: { draft?: string } };
      }[],
  );
  expect(
    calls.filter((call) => call.command === "ai_create_conversation"),
  ).toEqual([]);
  expect(
    calls.filter(
      (call) =>
        call.command === "ai_conversation_read" &&
        call.args.record?.draft?.startsWith("Unsent thought"),
    ),
  ).toEqual([]);
  expect(JSON.stringify(await stored(page))).not.toContain("Unsent thought");
  await page
    .getByRole("button", { name: "Back in this pane", exact: true })
    .click();
  await expect(page.locator(".view-chooser")).toBeVisible();
});

test("the first send lists the conversation before its response and keeps the current view", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 920 });
  await workspaceFixture(page, shellState, {
    aiConnection: { provider: "openai", endpoint: null },
    aiModel: "gpt-4o-mini",
    aiHoldResponse: true,
  });
  await page.goto("/");
  await (
    await navigation(page)
  )
    .getByLabel("New chat", { exact: true })
    .click();
  const message = page.getByRole("textbox", { name: "Message", exact: true });
  await message.fill("Remember the first message");
  await expect(page.locator(".conversation-row")).not.toContainText(
    "Remember the first message",
  );
  await message.press("Enter");
  await expect(
    page
      .locator(".conversation-row")
      .filter({ hasText: "Remember the first message" }),
  ).toHaveCount(1);
  await expect(page.locator(".chat-pane")).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Stop response", exact: true }),
  ).toBeVisible();
  await expect
    .poll(async () => {
      const document = await stored(page);
      return document?.layout.tabs.flatMap((tab) =>
        tab.panes.flatMap((pane) =>
          pane.navigation.entries.map((entry) => entry.target.kind),
        ),
      );
    })
    .toContain("conversation");
  const creates = await page.evaluate(() =>
    (
      Reflect.get(window, "__ipcCalls") as {
        command: string;
        args: { initial?: { draft: string } };
      }[]
    ).filter((call) => call.command === "ai_create_conversation"),
  );
  expect(creates).toHaveLength(1);
  expect(creates[0]!.args.initial?.draft).toBe("Remember the first message");
  await page
    .getByRole("button", { name: "Stop response", exact: true })
    .click();
});

async function expectCenteredIcon(control: Locator) {
  const offset = await control.evaluate((button) => {
    const target = button.getBoundingClientRect();
    const icon = button.querySelector("svg")!.getBoundingClientRect();
    return {
      x: icon.x + icon.width / 2 - (target.x + target.width / 2),
      y: icon.y + icon.height / 2 - (target.y + target.height / 2),
    };
  });
  expect(offset.x).toBeCloseTo(0, 2);
  expect(offset.y).toBeCloseTo(0, 2);
}

async function compactPaneHeader(page: Page) {
  await expect(async () => {
    const geometry = await page
      .locator(".maximized-pane-header")
      .evaluate((header) => ({
        header: header.getBoundingClientRect().toJSON(),
        controls: [
          ...header.querySelectorAll(".maximized-pane-toolbar button"),
        ].map((button) => button.getBoundingClientRect().toJSON()),
      }));
    expect(geometry.header.height).toBeGreaterThanOrEqual(52);
    expect(geometry.header.height).toBeLessThanOrEqual(56);
    expect(geometry.controls).toHaveLength(6);
    for (const control of geometry.controls) {
      expect(control.width).toBeGreaterThanOrEqual(44);
      expect(control.height).toBeGreaterThanOrEqual(44);
      expect(control.y + control.height / 2).toBeCloseTo(
        geometry.header.y + (geometry.header.height - 1) / 2,
        0,
      );
      expect(control.x).toBeGreaterThanOrEqual(geometry.header.x);
      expect(control.x + control.width).toBeLessThanOrEqual(
        geometry.header.x + geometry.header.width,
      );
    }
  }).toPass({ timeout: 5000 });
}

for (const viewport of [
  { width: 1440, height: 920, touch: false },
  { width: 1180, height: 820, touch: true },
  { width: 820, height: 1180, touch: true },
  { width: 390, height: 844, touch: true },
]) {
  test.describe(`pane controls at ${viewport.width}px`, () => {
    test.use({ hasTouch: viewport.touch });
    test(
      "compact maximization and standard move controls preserve pane state",
      {
        tag: viewport.width < 600 ? "@visual-mobile" : "@visual-desktop",
      },
      async ({ page, visual, visualEnabled }) => {
        const advanceSave = await layoutSaveClock(page, visualEnabled);
        await page.setViewportSize({ width: 1440, height: 920 });
        await workspaceFixture(page, shellState);
        await page.goto("/");
        const draft = "Keep this draft while moving between panes";
        await page
          .getByRole("textbox", { name: "Message", exact: true })
          .fill(draft);
        await (
          await paneOptions(page)
        )
          .getByRole("menuitem", { name: "Add pane to the right", exact: true })
          .click();
        await page
          .locator(".pane-tile")
          .last()
          .getByRole("button", { name: "Files", exact: true })
          .click();
        const ids = await page
          .locator(".pane-tile")
          .evaluateAll((panes) =>
            panes.map((pane) => pane.getAttribute("data-pane")!),
          );
        await advanceSave();
        await expect
          .poll(async () => (await stored(page))?.layout.tabs[0]?.panes.length)
          .toBe(2);
        const iconButtons = page.locator(
          ".pane-tile.active .pane-controls button",
        );
        await expect(iconButtons).toHaveCount(4);
        for (const control of await iconButtons.all()) {
          await expect(control).toHaveCSS("width", "44px");
          await expect(control).toHaveCSS("height", "44px");
          await expectCenteredIcon(control);
        }
        await expect(page.locator(".topic-panel > footer")).toHaveCount(0);
        await expect(page.locator(".layout-scroll")).toHaveCSS(
          "padding-bottom",
          "12px",
        );
        const panel = await page.locator(".topic-panel").boundingBox();
        const canvas = await page.locator(".layout-canvas").boundingBox();
        expect(
          panel!.y + panel!.height - canvas!.y - canvas!.height,
        ).toBeCloseTo(12, 0);
        const composer = page.getByRole("textbox", {
          name: "Message",
          exact: true,
        });
        const draftOverflow = () =>
          composer.evaluate((field) => field.scrollHeight - field.clientHeight);
        if (viewport.width >= 660)
          await expect.poll(draftOverflow).toBeLessThanOrEqual(1);
        if (viewport.width === 1440) {
          const activePane = page.locator(".pane-tile.active");
          await expect(activePane).toBeVisible();
          await expect(activePane).toHaveCSS("box-shadow", "none");
          expect(
            await activePane.evaluate((pane) => {
              const ring = getComputedStyle(pane, "::after");
              return {
                inset: ring.inset,
                pointerEvents: ring.pointerEvents,
                border: ring.borderTopWidth,
              };
            }),
          ).toEqual({ inset: "0px", pointerEvents: "none", border: "1px" });
          await visual.capture("layout.panes.active-contour");
        }
        const arrangement = (await stored(page))!.layout.tabs[0]!.layout;
        await composer.focus();
        const maximize = (await paneOptions(page)).getByRole("menuitem", {
          name: "Maximize pane",
          exact: true,
        });
        await expect(maximize.locator("svg")).toHaveCount(0);
        await maximize.click();
        const header = page.locator(".maximized-pane-header");
        await expect(header).toBeVisible();
        await expect(composer).toHaveCSS("height", "44px");
        await page.setViewportSize(viewport);
        if (viewport.width < 660)
          await expect(page.locator(".topic-window")).toHaveClass(
            /narrow-tabs/,
          );
        const restore = header.getByRole("button", {
          name: "Restore arrangement",
          exact: true,
        });
        await expect(restore).toHaveText("");
        await expect(restore).toHaveAttribute(
          "aria-description",
          "Restore arrangement",
        );
        const restoreIcon = await restore.locator("path").getAttribute("d");
        expect(restoreIcon).toBeTruthy();
        await expect(page.locator(".pane-tile:visible")).toHaveCount(1);
        await expect(page.locator(".pane-toolbar, .layout-footer")).toHaveCount(
          0,
        );
        await compactPaneHeader(page);
        if (viewport.touch && viewport.width >= 660) {
          const close = page.locator(".topic-tab.selected .tab-close");
          await expect(close).toHaveCSS("width", "44px");
          await expect(close).toHaveCSS("height", "44px");
          await expectCenteredIcon(close);
        }
        if (viewport.touch)
          expect(
            await page.evaluate(() => matchMedia("(pointer: coarse)").matches),
          ).toBe(true);
        await expect(composer).toHaveValue(draft);
        await expect.poll(draftOverflow).toBeLessThanOrEqual(1);
        if (viewport.width >= 660)
          await expect(composer).toHaveCSS("height", "44px");
        await visual.capture("layout.panes.maximized");
        const switcher = header.locator(".switch-pane");
        await switcher.focus();
        await page.keyboard.press("Enter");
        const dialog = page.getByRole("dialog", {
          name: "Switch pane",
          exact: true,
        });
        await expect(dialog.locator('[aria-current="true"]')).toBeFocused();
        await visual.capture("layout.panes.switch-list");
        await page.keyboard.press("Shift+Tab");
        await expect(
          dialog.getByRole("button", { name: "Close", exact: true }),
        ).toBeFocused();
        await page.keyboard.press("Shift+Tab");
        await expect(
          dialog.locator(".maximized-pane-list button").last(),
        ).toBeFocused();
        await page.keyboard.press("Tab");
        await expect(
          dialog.getByRole("button", { name: "Close", exact: true }),
        ).toBeFocused();
        await page.keyboard.press("Escape");
        await expect(switcher).toBeFocused();
        await switcher.click();
        await dialog.locator(".maximized-pane-list button").last().click();
        await expect(page.locator(".pane-tile:visible")).toHaveAttribute(
          "data-pane",
          ids[1]!,
        );
        await expect(switcher).toHaveAccessibleName("Switch pane: Files");
        await expect(switcher).toBeFocused();
        await advanceSave();
        await expect
          .poll(
            async () => (await stored(page))?.layout.tabs[0]?.maximizedPaneId,
          )
          .toBe(ids[1]);
        await switcher.click();
        await dialog.locator(".maximized-pane-list button").first().click();
        await expect(
          page.getByRole("textbox", { name: "Message", exact: true }),
        ).toHaveValue(draft);
        await (
          await navigation(page)
        )
          .getByRole("button", { name: "Files", exact: true })
          .click();
        await expect(switcher).toHaveAccessibleName("Switch pane: Files");
        await header
          .getByRole("button", { name: "Back in this pane", exact: true })
          .click();
        await expect(
          page.getByRole("textbox", { name: "Message", exact: true }),
        ).toHaveValue(draft);
        await expect(switcher).toBeFocused();
        await header
          .getByRole("button", { name: "Forward in this pane", exact: true })
          .click();
        await expect(switcher).toHaveAccessibleName("Switch pane: Files");
        await header
          .getByRole("button", { name: "Back in this pane", exact: true })
          .click();
        if (viewport.width >= 660) {
          const options = await paneOptions(page);
          const menuRestore = options.getByRole("menuitem", {
            name: "Restore arrangement",
            exact: true,
          });
          await expect(menuRestore).toBeVisible();
          await expect(options.locator("svg")).toHaveCount(0);
          await visual.capture("layout.panes.restore-menu");
          await page.keyboard.press("Escape");
        }
        await restore.click();
        await expect(header).toHaveCount(0);
        await advanceSave();
        await expect
          .poll(async () => (await stored(page))?.layout.tabs[0]?.layout)
          .toEqual(arrangement);
        await expect(
          page.getByRole("textbox", { name: "Message", exact: true }),
        ).toHaveValue(draft);
        if (viewport.width < 660)
          await expect(
            page.locator('.pane-pager [aria-current="true"]'),
          ).toBeFocused();
        else
          await expect(
            page.locator(".pane-tile.active .pane-title"),
          ).toBeFocused();
        await (
          await paneOptions(page)
        )
          .getByRole("menuitem", { name: "Move pane", exact: true })
          .click();
        const move = page.getByRole("dialog", {
          name: "Move pane",
          exact: true,
        });
        await expect(move.locator(".situate-select")).toHaveCount(2);
        const target = move.getByLabel("Beside pane", { exact: true });
        const position = move.getByLabel("Position", { exact: true });
        await expect(target).toBeFocused();
        for (const control of [
          target,
          position,
          move.getByRole("button", { name: "Move", exact: true }),
          move.getByRole("button", { name: "Cancel", exact: true }),
        ]) {
          const box = (await control.boundingBox())!;
          expect(box.height).toBeGreaterThanOrEqual(48);
          expect(box.width).toBeGreaterThanOrEqual(44);
        }
        await chooseSelect(position, "top");
        await visual.capture("layout.panes.move-form");
        await move.getByRole("button", { name: "Move", exact: true }).click();
        await expect(move).not.toBeVisible();
        await advanceSave();
        await expect
          .poll(async () => (await stored(page))?.layout.tabs[0]?.layout)
          .toMatchObject({
            kind: "split",
            axis: "column",
            first: { kind: "pane", id: ids[0] },
            second: { kind: "pane", id: ids[1] },
          });
        await expect(
          page.getByRole("textbox", { name: "Message", exact: true }),
        ).toHaveValue(draft);
      },
    );
  });
}

test.describe("localized maximized pane titles", () => {
  test.use({ locale: "de-DE" });
  for (const width of [1440, 390]) {
    test(
      `long pane titles remain accessible at ${width}px`,
      { tag: width < 600 ? "@visual-mobile" : "@visual-desktop" },
      async ({ page, visual }) => {
        const title =
          "Community garden planning — spring planting, summer watering and observations for the following season";
        const panes = [
          {
            id: "chat",
            navigation: {
              cursor: 0,
              entries: [
                {
                  id: "chat-entry",
                  target: {
                    kind: "conversation" as const,
                    conversationId: "legacy",
                  },
                  presentation: null,
                },
              ],
            },
          },
          {
            id: "empty",
            navigation: {
              cursor: 0,
              entries: [
                {
                  id: "empty-entry",
                  target: { kind: "empty" as const },
                  presentation: null,
                },
              ],
            },
          },
        ];
        const document: Document = {
          version: 1,
          pinnedViews: ["files"],
          layout: {
            activeTabId: "garden-topic",
            closedTabs: [],
            tabs: [
              {
                id: "garden-topic",
                name: "",
                activePaneId: "chat",
                maximizedPaneId: "chat",
                conversationIds: ["legacy"],
                panes,
                layout: {
                  kind: "split",
                  id: "split",
                  axis: "row",
                  ratio: 0.5,
                  first: { kind: "pane", id: "chat" },
                  second: { kind: "pane", id: "empty" },
                },
              },
            ],
          },
        };
        await page.setViewportSize({ width, height: width < 600 ? 844 : 920 });
        await workspaceFixture(
          page,
          { ...shellState, mobile: width < 600 },
          {
            aiConversationTitle: title,
            layout: {
              records: { garden: { revision: "saved-layout", data: document } },
            },
            localization: {
              language: "de",
              formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
              writable: true,
            },
          },
        );
        await page.goto("/");
        const header = page.locator(".maximized-pane-header");
        const switcher = header.locator(".switch-pane");
        await expect(switcher).toHaveAccessibleName(
          `Bereich wechseln: ${title}`,
        );
        await compactPaneHeader(page);
        if (width < 600)
          expect(
            await switcher
              .locator("span")
              .evaluate((label) => label.scrollWidth > label.clientWidth),
          ).toBe(true);
        await visual.capture("layout.panes.maximized-long-title");
        await switcher.click();
        const dialog = page.getByRole("dialog", {
          name: "Bereich wechseln",
          exact: true,
        });
        const current = dialog.locator('[aria-current="true"]');
        await expect(current).toContainText(title);
        expect(
          await current.evaluate(
            (item) => item.scrollWidth <= item.clientWidth,
          ),
        ).toBe(true);
        await visual.capture("layout.panes.switch-list-long-title");
        await page.keyboard.press("Escape");
        await expect(switcher).toBeFocused();
        await page.reload();
        await expect(switcher).toHaveAccessibleName(
          `Bereich wechseln: ${title}`,
        );
        await expect(page.locator(".pane-tile")).toHaveCount(1);
        await header
          .getByRole("button", {
            name: "Anordnung wiederherstellen",
            exact: true,
          })
          .click();
        await expect(header).toHaveCount(0);
        await expect
          .poll(
            async () => (await stored(page))?.layout.tabs[0]?.maximizedPaneId,
          )
          .toBeNull();
      },
    );
  }
});

test("tab selection and dialog feedback do not delay navigation or saving", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 920 });
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await expect(page.getByRole("tab")).toHaveCount(1);
  await newTab(page);

  const first = page.getByRole("tab").first();
  const second = page.getByRole("tab").last();
  await first.click();
  await expect(first).toHaveAttribute("aria-selected", "true");
  await first.press("ArrowRight");
  await expect(second).toBeFocused();
  await expect(second).toHaveAttribute("aria-selected", "true");
  const panel = await second.getAttribute("aria-controls");
  await expect(page.getByRole("tabpanel")).toHaveAttribute("id", panel!);
  const marker = () =>
    second.evaluate((element) => {
      const style = getComputedStyle(element.parentElement!, "::after");
      return { visible: style.visibility, duration: style.transitionDuration };
    });
  await expect.poll(marker).toEqual({ visible: "visible", duration: "0.16s" });

  await page.locator(".tab-header .tab-actions-trigger").click();
  const renameItem = page.getByRole("menuitem", {
    name: /^(Rename|Rename tab)$/,
  });
  await renameItem.hover();
  await page.mouse.down();
  await expect(renameItem).toHaveCSS("box-shadow", /0px 3px 2px -1px inset/);
  await page.mouse.up();
  const dialog = page.getByRole("dialog", { name: "Rename tab", exact: true });
  const field = dialog.getByRole("textbox", { name: "Tab name" });
  await expect(field).toBeFocused();
  const backdrop = () =>
    dialog.evaluate(
      (element) => getComputedStyle(element, "::backdrop").animationDuration,
    );
  await expect.poll(backdrop).toBe("0.16s");

  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect.poll(backdrop).toBe("0s");
  await expect.poll(marker).toEqual({ visible: "visible", duration: "0s" });
  const save = dialog.getByRole("button", { name: "Save", exact: true });
  await field.fill("Reading");
  await save.hover();
  const hoverFill = await save.evaluate(
    (element) => getComputedStyle(element).backgroundColor,
  );
  await page.mouse.down();
  await expect(save).toHaveCSS("background-color", hoverFill);
  await expect(save).toHaveCSS("box-shadow", /0px 3px 2px -1px inset/);
  await expect(dialog).toBeVisible();
  await page.mouse.up();
  await expect(dialog).not.toBeVisible();
  await expect(second).toHaveText("Reading");
});

async function rename(page: Page, name: string) {
  await page.locator(".tab-header .tab-actions-trigger").click();
  await page.getByRole("menuitem", { name: /^(Rename|Rename tab)$/ }).click();
  const dialog = page.getByRole("dialog", { name: "Rename tab", exact: true });
  await dialog
    .getByRole("textbox", { name: "Tab name", exact: true })
    .fill(name);
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
}
async function closeTab(page: Page) {
  const tab = page.locator(".topic-tab.selected");
  if (await tab.isVisible()) {
    await tab.hover();
    await tab.locator(".tab-close").click();
  } else {
    await page.locator(".tab-header .tab-actions-trigger").click();
    await page
      .getByRole("menuitem", { name: "Close tab", exact: true })
      .click();
  }
}

for (const viewport of [
  { width: 1440, height: 920 },
  { width: 390, height: 844 },
]) {
  test(
    `tabs close directly and in groups without losing drafts at ${viewport.width}px`,
    { tag: viewport.width < 600 ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual, visualEnabled }) => {
      const advanceSave = await layoutSaveClock(page, visualEnabled);
      await page.setViewportSize(viewport);
      await workspaceFixture(page, {
        ...shellState,
        mobile: viewport.width < 600,
      });
      await page.goto("/");
      await page
        .getByRole("textbox", { name: "Message", exact: true })
        .fill("Keep this draft after closing its tab");
      await rename(page, "Draft");
      await newTab(page);
      await rename(page, "Other");
      await newTab(page);
      await rename(page, "Keep");
      const menu = () =>
        page.locator(".tab-header .tab-actions-trigger").click();
      const action = (name: string) =>
        page.getByRole("menuitem", { name, exact: true }).click();
      if (viewport.width > 600) {
        const other = page.locator(".topic-tab").filter({
          has: page.getByRole("tab", { name: "Other", exact: true }),
        });
        const close = other.getByRole("button", {
          name: "Close tab: Other",
          exact: true,
        });
        await page.mouse.move(0, 0);
        for (const control of await page
          .locator(".topic-tab .tab-close")
          .all()) {
          await expect(control).toHaveCSS("opacity", "1");
          await expect(control).toHaveCSS("pointer-events", "auto");
          await expectCenteredIcon(control);
        }
        const tabWidth = (await other.boundingBox())!.width;
        await visual.capture("layout.tabs.close-controls-visible");
        await close.hover();
        await expect(page.getByRole("tooltip")).toHaveText("Close tab");
        expect((await other.boundingBox())!.width).toBe(tabWidth);
        await expectCenteredIcon(close);
        await expectCenteredIcon(
          page.locator(".topic-tab.selected .tab-close"),
        );
        await visual.capture("layout.tabs.close-button-hover");
        await close.click();
        await expect(
          page.getByRole("tab", { name: "Keep", exact: true }),
        ).toHaveAttribute("aria-selected", "true");
        await expect(page.getByRole("tab")).toHaveCount(2);
        await menu();
        await action("Reopen closed tab");
        await page.getByRole("tab", { name: "Keep", exact: true }).click();
      }
      await advanceSave();
      await expect
        .poll(async () =>
          (await stored(page))?.layout.tabs.map((tab) => tab.name),
        )
        .toEqual(["Draft", "Other", "Keep"]);
      const original = (await stored(page))!.layout.tabs;
      await menu();
      await expect(
        page.getByRole("menuitem", { name: "Close other tabs", exact: true }),
      ).toBeEnabled();
      await visual.capture("layout.tabs.bulk-menu");
      await action("Close other tabs");
      await advanceSave();
      await expect
        .poll(async () => (await stored(page))?.layout.tabs)
        .toEqual([original[2]]);
      await menu();
      await expect(
        page.getByRole("menuitem", { name: "Close other tabs", exact: true }),
      ).toBeDisabled();
      await action("Reopen closed tab");
      await menu();
      await action("Reopen closed tab");
      await advanceSave();
      await expect
        .poll(async () => (await stored(page))?.layout.tabs)
        .toEqual(original);
      await menu();
      await action("Close all tabs");
      await expect(
        page.getByRole("heading", {
          name: "What would you like here?",
          exact: true,
        }),
      ).toBeVisible();
      await advanceSave();
      await expect
        .poll(async () => (await stored(page))?.layout.tabs.length)
        .toBe(1);
      const empty = (await stored(page))!.layout.tabs[0]!;
      expect(original.map((tab) => tab.id)).not.toContain(empty.id);
      expect(empty.panes[0]!.navigation.entries[0]!.target).toEqual({
        kind: "empty",
      });
      await visual.capture("layout.tabs.empty-after-close-all");
      await menu();
      await action("Reopen closed tab");
      await expect(
        page.getByRole("textbox", { name: "Message", exact: true }),
      ).toHaveValue("Keep this draft after closing its tab");
      if (viewport.width > 600) {
        await page.getByRole("tab", { name: "Draft", exact: true }).focus();
        await page.keyboard.press("Tab");
        const close = page.getByRole("button", {
          name: "Close tab: Draft",
          exact: true,
        });
        await expect(close).toBeFocused();
        await expect(close).toHaveCSS("opacity", "1");
        await page.keyboard.press("Enter");
        await expect(
          page.getByRole("tab", { name: "New tab", exact: true }),
        ).toBeFocused();
      } else await closeTab(page);
      await advanceSave();
      await expect
        .poll(async () => (await stored(page))?.layout.tabs)
        .toEqual([empty]);
      await page.reload();
      await expect(
        page.getByRole("heading", {
          name: "What would you like here?",
          exact: true,
        }),
      ).toBeVisible();
      await menu();
      await action("Reopen closed tab");
      if (viewport.width > 600)
        await expect(
          page.getByRole("tab", { name: "Draft", exact: true }),
        ).toBeVisible();
      else
        await expect(page.locator(".mobile-tab-trigger")).toContainText(
          "Draft",
        );
      await advanceSave();
      await expect
        .poll(async () => (await stored(page))?.layout.activeTabId)
        .toBe(original[0]!.id);
    },
  );
}

for (const platform of [
  {
    name: "macOS",
    userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
    splitModifier: "Alt+Shift+Meta",
    focus: "Alt+Meta+ArrowLeft",
    focusDown: "Alt+Meta+ArrowDown",
    tab: "Meta+t",
    closePane: "Alt+Meta+w",
    closeActiveView: "Shift+Meta+d",
    maximize: "Shift+Meta+Enter",
    settings: "Meta+,",
    newChat: "Meta+n",
  },
  {
    name: "Windows",
    userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
    splitModifier: "Control+Alt+Shift",
    focus: "Alt+ArrowLeft",
    focusDown: "Alt+ArrowDown",
    tab: "Control+t",
    closePane: "Control+w",
    closeActiveView: "Control+Shift+w",
    maximize: "Control+Shift+Enter",
    settings: "Control+,",
    newChat: "Control+n",
  },
]) {
  test.describe(platform.name, () => {
    test.use({ userAgent: platform.userAgent });
    test("layout shortcuts preserve the draft and respect an open modal", async ({
      page,
    }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      await workspaceFixture(page, shellState);
      await page.goto("/");
      const composer = page.getByRole("textbox", {
        name: "Message",
        exact: true,
      });
      await composer.fill("A draft to keep");
      await composer.press(`${platform.splitModifier}+ArrowRight`);
      const activePane = page.locator(".pane-tile.active");
      await expect(
        activePane
          .locator(".view-chooser")
          .getByRole("button", { name: "New chat", exact: true }),
      ).toBeFocused();
      await page.keyboard.press(platform.focus);
      await expect(
        activePane.getByRole("textbox", { name: "Message", exact: true }),
      ).toHaveValue("A draft to keep");

      const options = await paneOptions(page);
      await expect(options).toBeVisible();
      await page.keyboard.press(platform.tab);
      await expect(options).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(page.getByRole("tab")).toHaveCount(1);
      await page.keyboard.press(platform.tab);
      await expect(page.getByRole("tab")).toHaveCount(2);
      await expect(composer).toHaveCount(0);
      await page.keyboard.press("Control+Shift+Tab");
      await expect(composer).toHaveValue("A draft to keep");
    });

    test("default shortcuts maximize and restore the active pane and open Settings", async ({
      page,
    }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      await workspaceFixture(page, shellState);
      await page.goto("/");
      const pane = page.locator(".pane-tile.active");
      const composer = pane.getByRole("textbox", {
        name: "Message",
        exact: true,
      });
      await composer.fill("Keep this draft");
      await composer.press(`${platform.splitModifier}+ArrowRight`);
      await page.keyboard.press(platform.focus);
      await composer.press(platform.maximize);
      const restore = page.getByRole("button", {
        name: "Restore arrangement",
        exact: true,
      });
      await expect(restore).toBeVisible();
      await expect(composer).toHaveValue("Keep this draft");
      await composer.press(platform.maximize);
      await expect(restore).toBeHidden();
      await expect(page.locator(".pane-tile")).toHaveCount(2);
      await expect(composer).toHaveValue("Keep this draft");

      await composer.press(platform.settings);
      await expect(
        pane.getByRole("heading", { name: "Settings", exact: true }),
      ).toBeVisible();
    });

    test("split shortcuts insert and focus an empty pane above and below", async ({
      page,
    }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      await workspaceFixture(page, shellState);
      await page.goto("/");
      const draft = page.getByRole("textbox", { name: "Message", exact: true });
      await draft.fill("Keep this draft");
      const panes = page.locator(".pane-tile");
      const newChat = { name: "New chat", exact: true };
      await draft.press(`${platform.splitModifier}+ArrowUp`);
      await expect(panes).toHaveCount(2);
      await expect(
        panes.first().locator(".view-chooser").getByRole("button", newChat),
      ).toBeFocused();
      await page.keyboard.press(platform.focusDown);
      await expect(panes.last()).toHaveClass(/\bactive\b/);
      await page.keyboard.press(`${platform.splitModifier}+ArrowDown`);
      await expect(panes).toHaveCount(3);
      await expect(
        panes.last().locator(".view-chooser").getByRole("button", newChat),
      ).toBeFocused();
      await expect(
        panes.nth(1).getByRole("textbox", { name: "Message", exact: true }),
      ).toHaveValue("Keep this draft");
    });

    test("shortcuts create a chat and close a pane without closing its tab", async ({
      page,
    }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      await workspaceFixture(page, shellState);
      await page.goto("/");
      const tabs = page.getByRole("tab");
      const panes = page.getByRole("tabpanel").locator(".pane-tile");
      const draft = { name: "Message", exact: true };
      const original = panes.first().getByRole("textbox", draft);
      await original.fill("Original draft");
      await original.press(`${platform.splitModifier}+ArrowRight`);
      await expect(panes).toHaveCount(2);
      await page.keyboard.press(platform.newChat);
      const newChat = panes.last().getByRole("textbox", draft);
      await expect(newChat).toBeFocused();
      await page.keyboard.type("Start typing immediately");
      await expect(newChat).toHaveValue("Start typing immediately");
      await expect(original).toHaveValue("Original draft");
      await expect(tabs).toHaveCount(1);
      await newChat.press(platform.closePane);
      await expect(panes).toHaveCount(1);
      await expect(original).toHaveValue("Original draft");

      await page.keyboard.press(platform.tab);
      await expect(tabs).toHaveCount(2);
      await expect(tabs.last()).toHaveAttribute("aria-selected", "true");
      const selectedTab = tabs.last();
      const activePane = panes.first();
      const paneId = (await activePane.getAttribute("data-pane"))!;
      await page.keyboard.press(platform.closePane);
      await expect(tabs).toHaveCount(2);
      await expect(selectedTab).toHaveAttribute("aria-selected", "true");
      await expect(activePane).not.toHaveAttribute("data-pane", paneId);
      await page
        .getByRole("button", { name: /^Close tab:/ })
        .last()
        .click();
      await expect(tabs).toHaveCount(1);
      await expect(original).toHaveValue("Original draft");
    });

    test("the close-active-view shortcut closes its tab when only one pane remains", async ({
      page,
    }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      await workspaceFixture(page, shellState);
      await page.goto("/");
      const composer = page.getByRole("textbox", {
        name: "Message",
        exact: true,
      });
      await composer.fill("Keep the original tab");
      await page.keyboard.press(platform.tab);
      const tabs = page.getByRole("tab");
      await expect(tabs).toHaveCount(2);
      await expect(tabs.last()).toHaveAttribute("aria-selected", "true");
      await page.keyboard.press(platform.closeActiveView);
      await expect(tabs).toHaveCount(1);
      await expect(composer).toHaveValue("Keep the original tab");
      await page.keyboard.press(platform.closeActiveView);
      await expect(tabs).toHaveCount(1);
      await expect(tabs.first()).toHaveText("New tab");
      await expect(
        page.locator(".pane-tile.active .view-chooser"),
      ).toBeVisible();
      await page.locator(".tab-header .tab-actions-trigger").click();
      await page
        .getByRole("menuitem", { name: "Reopen closed tab", exact: true })
        .click();
      await expect(composer).toHaveValue("Keep the original tab");
    });

    test("tab shortcuts still switch tabs while a title tooltip is visible", async ({
      page,
    }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      await workspaceFixture(page, shellState);
      await page.goto("/");
      await expect(page.getByRole("tab", { name: "New chat" })).toBeVisible();
      await newTab(page);
      const first = page.getByRole("tab", { name: "New chat", exact: true });
      const second = page.getByRole("tab", { name: "New tab", exact: true });
      const tooltip = page.getByRole("tooltip");
      await expect(second).toHaveAttribute("aria-selected", "true");
      await page.mouse.move(0, 0);
      await page.keyboard.press("End");
      await page.keyboard.press("Control+Shift+Tab");
      await expect(first).toBeFocused();
      await expect(tooltip).toHaveText("New chat");
      await page.keyboard.press("Control+Tab");
      await expect(second).toHaveAttribute("aria-selected", "true");
      await expect(second).toBeFocused();
      await expect(tooltip).toHaveText("New tab");
      await page.keyboard.press("Control+Shift+Tab");
      await expect(first).toHaveAttribute("aria-selected", "true");

      await page.locator(".tab-header .tab-actions-trigger").click();
      const menu = page.getByRole("menu");
      await expect(menu).toBeVisible();
      await page.keyboard.press(platform.tab);
      await expect(menu).toBeVisible();
      await expect(page.getByRole("tab")).toHaveCount(2);
    });
  });
}

test("a new chat focuses its composer and accepts a send before AI access is ready", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState, { layout: { records: {} } });
  await page.goto("/");
  await page.evaluate(() => {
    const native = Reflect.get(window, "__TAURI_INTERNALS__") as {
      invoke(command: string, args: unknown): Promise<unknown>;
    };
    const invoke = native.invoke;
    const access = new Promise<void>((resolve) => {
      Reflect.set(window, "__releaseChatAccess", resolve);
    });
    native.invoke = async (command, args) => {
      if (command === "ai_preview_conversation_status") await access;
      return invoke(command, args);
    };
  });
  const chooser = page.getByRole("region", {
    name: "Open a view",
    exact: true,
  });
  await chooser.getByRole("button", { name: "New chat", exact: true }).click();
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await expect(composer).toBeFocused();
  await page.keyboard.type("A first message");
  await expect(composer).toHaveValue("A first message");
  await page.getByRole("button", { name: "Send message", exact: true }).click();
  expect(await nativeRequests(page)).toHaveLength(0);

  await page.evaluate(() => Reflect.get(window, "__releaseChatAccess")());
  await expect(page.locator(".message.user p")).toHaveText("A first message");
  expect(await nativeRequests(page)).toHaveLength(1);
});

test("the same pane controls move from the tab strip to each pane after splitting", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await composer.fill("Keep this draft");
  const controls = (surface: ReturnType<Page["locator"]>) =>
    surface.locator(".pane-controls").getByRole("button");
  const tabHeader = page.locator(".tab-header");
  await expect(page.locator(".pane-toolbar")).toHaveCount(0);
  await expect(controls(tabHeader)).toHaveCount(3);
  const closePane = (surface: ReturnType<Page["locator"]>) =>
    surface.getByRole("button", { name: "Close pane", exact: true });
  await expect(closePane(page.locator(".topic-workarea"))).toHaveCount(0);
  const stripControls = await controls(tabHeader).evaluateAll((buttons) =>
    buttons.map((button) => ({
      icon: button.querySelector("path")?.getAttribute("d"),
      width: button.getBoundingClientRect().width,
      height: button.getBoundingClientRect().height,
    })),
  );
  const menu = await paneOptions(page);
  await expect(menu.getByRole("menuitem")).toHaveCount(3);
  await menu.getByRole("menuitem", { name: "Add pane to the right" }).click();

  const panes = page.locator(".pane-tile");
  await expect(panes).toHaveCount(2);
  await expect(controls(tabHeader)).toHaveCount(0);
  for (const pane of await panes.all()) {
    await expect(controls(pane).nth(0)).toHaveAccessibleName(
      "Back in this pane",
    );
    await expect(controls(pane).nth(1)).toHaveAccessibleName(
      "Forward in this pane",
    );
    await expect(controls(pane).nth(2)).toHaveAccessibleName(/^Pane layout:/);
    await expect(controls(pane).nth(3)).toHaveAccessibleName("Close pane");
    await expect(controls(pane)).toHaveCount(4);
    for (const [index, expected] of stripControls.entries()) {
      const control = controls(pane).nth(index);
      await expect(control.locator("path")).toHaveAttribute(
        "d",
        expected.icon!,
      );
      await expect(control).toHaveCSS("width", `${expected.width}px`);
      await expect(control).toHaveCSS("height", `${expected.height}px`);
    }
  }

  const leftTrigger = panes.first().locator(".pane-options-trigger");
  await leftTrigger.click();
  await expect(
    menu.getByRole("menuitem", { name: "Close pane", exact: true }),
  ).toHaveCount(0);
  await leftTrigger.click();
  await expect(menu).not.toBeVisible();
  await closePane(panes.last()).press("Enter");
  await expect(panes).toHaveCount(1);
  await expect(composer).toHaveValue("Keep this draft");
  await expect(closePane(page.locator(".topic-workarea"))).toHaveCount(0);
  const selectedTab = page.getByRole("tab", { selected: true });
  await expect(selectedTab).toBeFocused();
  const tabId = await selectedTab.getAttribute("id");
  await paneOptions(page);
  await menu.getByRole("menuitem", { name: "Close pane", exact: true }).click();
  await expect(selectedTab).toHaveAttribute("id", tabId!);
  await expect(page.getByRole("region", { name: "Open a view" })).toBeVisible();
});

for (const mode of ["maximized", "narrow"] as const) {
  test(`close the displayed pane in a ${mode} layout`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 920 });
    await workspaceFixture(page, shellState);
    await page.goto("/");
    await expect(
      page.getByRole("textbox", { name: "Message", exact: true }),
    ).toBeVisible();
    await (
      await paneOptions(page)
    )
      .getByRole("menuitem", { name: "Add pane to the right" })
      .click();
    const panes = page.locator(".pane-tile");
    await expect(panes).toHaveCount(2);
    const original = panes.first();
    const originalId = await original.getAttribute("data-pane");
    if (mode === "maximized") {
      await (
        await paneOptions(page)
      )
        .getByRole("menuitem", { name: "Maximize pane", exact: true })
        .click();
    } else await page.setViewportSize({ width: 390, height: 920 });
    const header = page.locator(
      mode === "maximized" ? ".maximized-pane-header" : ".mobile-pane-header",
    );
    await expect(header).toBeVisible();
    const menu = await paneOptions(page);
    await expect(menu).toBeVisible();
    await expect(
      menu.getByRole("menuitem", { name: "Close pane", exact: true }),
    ).toHaveCount(0);
    await page.keyboard.press("Escape");
    await header
      .getByRole("button", { name: "Close pane", exact: true })
      .click();
    await expect(header).toHaveCount(0);
    await expect(panes).toHaveCount(1);
    expect(await panes.first().getAttribute("data-pane")).toBe(originalId);
    await expect(
      page.getByRole("button", { name: "Close pane", exact: true }),
    ).toHaveCount(0);
  });
}

test("pane grips move between all four edges with real pointer gestures", async ({
  page,
  visualEnabled,
}) => {
  const advanceSave = await layoutSaveClock(page, visualEnabled);
  await page.setViewportSize({ width: 1440, height: 920 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await expect(
    page.getByRole("textbox", { name: "Message", exact: true }),
  ).toBeVisible();
  await (
    await paneOptions(page)
  )
    .getByRole("menuitem", { name: "Add pane to the right", exact: true })
    .click();
  await expect(
    page.locator(".pane-tile.active .view-chooser").getByRole("button", {
      name: "New chat",
      exact: true,
    }),
  ).toBeFocused();
  const ids = await page
    .locator(".pane-tile")
    .evaluateAll((items) =>
      items.map((item) => item.getAttribute("data-pane")!),
    );
  const source = page.locator(`[data-pane="${ids[0]}"]`);
  const target = page.locator(`[data-pane="${ids[1]}"]`);
  for (const edge of ["top", "right", "bottom", "left"] as const) {
    const grip = (await source.locator(".pane-grip").boundingBox())!;
    await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
    await page.mouse.down();
    await page.mouse.move(grip.x + 30, grip.y + 10, { steps: 5 });
    const drop = target.locator(`.drop-${edge}`);
    await expect(drop).toBeVisible();
    const box = (await drop.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, {
      steps: 10,
    });
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.up();
    await expect(page.locator(".drop-targets")).toHaveCount(0);
    await expect
      .poll(async () => {
        const a = (await source.boundingBox())!;
        const b = (await target.boundingBox())!;
        return edge === "top"
          ? a.y + a.height <= b.y
          : edge === "bottom"
            ? b.y + b.height <= a.y
            : edge === "left"
              ? a.x + a.width <= b.x
              : b.x + b.width <= a.x;
      })
      .toBe(true);
    await advanceSave();
    await expect
      .poll(async () => (await stored(page))?.layout.tabs[0]?.layout)
      .toMatchObject({
        kind: "split",
        axis: edge === "top" || edge === "bottom" ? "column" : "row",
        first: {
          kind: "pane",
          id: ids[edge === "top" || edge === "left" ? 0 : 1],
        },
        second: {
          kind: "pane",
          id: ids[edge === "top" || edge === "left" ? 1 : 0],
        },
      });
  }
});

for (const width of [1440, 1000]) {
  test(`middle-click opens sidebar views in new tabs at ${width}px`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: 920 });
    await workspaceFixture(page, shellState);
    await page.goto("/");
    const chat = page.getByRole("tab", { name: "New chat", exact: true });
    const message = page.getByRole("textbox", { name: "Message", exact: true });
    await message.fill("Keep this draft");
    await expect(page.getByRole("tab")).toHaveCount(1);

    for (const name of ["Settings", "Plugins", "Files", "Files"]) {
      const sidebar = await navigation(page);
      await sidebar.getByRole("button", { name, exact: true }).click({
        button: "middle",
      });
      const tab = page.getByRole("tab", { name, exact: true, selected: true });
      await expect(tab).toBeFocused();
      await expect(chat).toHaveAttribute("aria-selected", "false");
      await expect(
        name === "Files"
          ? page.getByRole("group", { name: "Workspace files", exact: true })
          : page.getByRole("heading", { name, exact: true }),
      ).toBeVisible();
    }

    await expect(page.getByRole("tab")).toHaveCount(5);
    await expect(
      page.getByRole("tab", { name: "Files", exact: true }),
    ).toHaveCount(2);
    await chat.click();
    await expect(message).toHaveValue("Keep this draft");
  });
}

test("middle-click closes the tab under the pointer", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 920 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  const chat = page.getByRole("tab", { name: "New chat", exact: true });
  const message = page.getByRole("textbox", { name: "Message", exact: true });
  await message.fill("Keep this draft");
  await newTab(page);
  await (
    await navigation(page)
  )
    .getByRole("button", { name: "Files", exact: true })
    .click();
  const files = page.getByRole("tab", { name: "Files", exact: true });
  await expect(files).toHaveAttribute("aria-selected", "true");
  await chat.click({ button: "middle" });
  await expect(chat).toHaveCount(0);
  await expect(files).toHaveAttribute("aria-selected", "true");
  await files.click({ button: "middle" });
  await expect(files).toHaveCount(0);
  await expect(page.locator(".view-chooser")).toBeVisible();
});

test("mouse history buttons navigate the focused pane, not the pane under the pointer", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 920 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  const panes = page.locator(".pane-tile");
  const focused = panes.first();
  const other = panes.last();
  const message = focused.getByRole("textbox", {
    name: "Message",
    exact: true,
  });
  await message.fill("Keep this draft");
  await (
    await paneOptions(page)
  )
    .getByRole("menuitem", { name: "Add pane to the right", exact: true })
    .click();
  await expect(panes).toHaveCount(2);
  await message.focus();
  await (
    await navigation(page)
  )
    .getByRole("button", { name: "Files", exact: true })
    .click();
  await expect(focused.locator(".file-browser")).toBeVisible();
  await expect(other.locator(".view-chooser")).toBeVisible();

  const pressSideButton = async (button: 3 | 4) => {
    await other.dispatchEvent("pointerdown", { button, pointerType: "mouse" });
    // Playwright's mouse API only supports left, middle and right.
    await other.dispatchEvent("mouseup", { button });
  };
  await pressSideButton(3);
  await expect(message).toHaveValue("Keep this draft");
  await expect(other.locator(".view-chooser")).toBeVisible();

  await pressSideButton(4);
  await expect(focused.locator(".file-browser")).toBeVisible();
  await expect(focused).toHaveClass(/active/);
  await expect(other.locator(".view-chooser")).toBeVisible();
});

test(
  "main navigation reveals an open conversation while pane Back permits two shared displays",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 920 });
    await workspaceFixture(page, shellState);
    await page.goto("/");
    await page
      .getByRole("textbox", { name: "Message", exact: true })
      .fill("One conversation, two displays");
    await (
      await paneOptions(page)
    )
      .getByRole("menuitem", { name: "Add pane to the right", exact: true })
      .click();
    const panel = page.getByRole("tabpanel");
    const panes = panel.locator(".pane-tile");
    await expect(panes).toHaveCount(2);
    await panes
      .last()
      .getByRole("button", { name: "Files", exact: true })
      .click();
    await panes
      .first()
      .getByRole("textbox", { name: "Message", exact: true })
      .focus();
    await (
      await navigation(page)
    )
      .getByRole("button", { name: "Files", exact: true })
      .click();
    await panes.last().locator(".pane-title").click();
    await (
      await navigation(page)
    )
      .locator(".conversation-destination")
      .first()
      .click();
    await expect(
      panes.last().getByRole("textbox", { name: "Message", exact: true }),
    ).toHaveValue("One conversation, two displays");
    await panes
      .first()
      .getByRole("button", { name: "Back in this pane", exact: true })
      .click();
    await expect(
      page.getByRole("textbox", { name: "Message", exact: true }),
    ).toHaveCount(2);
    await panes
      .first()
      .getByRole("textbox", { name: "Message", exact: true })
      .fill("Shared draft updated from the first display");
    await expect(
      panes.last().getByRole("textbox", { name: "Message", exact: true }),
    ).toHaveValue("Shared draft updated from the first display");
    await visual.capture("layout.conversation.history-duplicate");
    await (
      await navigation(page)
    )
      .getByRole("button", { name: "Files", exact: true })
      .click();
    await expect(panes.first().locator(".file-browser")).toBeVisible();
    await (
      await navigation(page)
    )
      .locator(".conversation-destination")
      .first()
      .click();
    await expect(panes.last()).toHaveClass(/active/);
    await expect(panes.first().locator(".file-browser")).toBeVisible();
    await newTab(page);
    await expect(panel.locator(".view-chooser")).toBeVisible();
    await (
      await navigation(page)
    )
      .locator(".conversation-destination")
      .first()
      .click();
    await expect(panes).toHaveCount(2);
    await expect(panes.last()).toHaveClass(/active/);
    await expect(page.getByRole("tab")).toHaveCount(2);
    await expect(
      page.getByRole("textbox", { name: "Message", exact: true }),
    ).toHaveCount(1);
    await visual.capture("layout.conversation.revealed-existing-topic");
    await panes.first().getByRole("searchbox", { name: "Find a file" }).focus();
    await expect(panes.first()).toHaveClass(/active/);
    await expect(panes.last()).not.toHaveClass(/active/);
    const divider = page.getByRole("separator", {
      name: "Resize panes",
      exact: true,
    });
    // Restored splits expose minimum bounds until ResizeObserver measures them.
    await expect
      .poll(
        async () =>
          Number(await divider.getAttribute("aria-valuenow")) -
          Number(await divider.getAttribute("aria-valuemin")),
      )
      .toBeGreaterThan(8);
    const originalSize = Number(await divider.getAttribute("aria-valuenow"));
    await divider.focus();
    await divider.press("ArrowLeft");
    await expect(divider).toHaveAttribute(
      "aria-valuenow",
      String(originalSize - 8),
    );
    await visual.capture("layout.conversation.resized-files-active");
    const calls = await page.evaluate(
      () => Reflect.get(window, "__ipcCalls") as { command: string }[],
    );
    expect(
      calls.filter((call) =>
        ["ai_create_conversation", "ai_begin", "ai_request"].includes(
          call.command,
        ),
      ),
    ).toEqual([]);
  },
);

test(
  "chat panes keep independent model overrides while another conversation runs",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 920 });
    await workspaceFixture(page, shellState, {
      aiConnection: { provider: "openai", endpoint: null },
      aiModel: "gpt-5.4",
      showInlineModel: true,
      aiHoldResponse: true,
    });
    await page.goto("/");
    await expect(
      page.getByRole("button", { name: "Model", exact: true }),
    ).toHaveAttribute("aria-description", /gpt-5\.4/u);
    await (
      await paneOptions(page)
    )
      .getByRole("menuitem", { name: "Add pane to the right", exact: true })
      .click();
    const panes = page.locator(".pane-tile");
    await panes
      .last()
      .getByRole("button", { name: "New chat", exact: true })
      .click();
    await expect(
      page.getByRole("button", { name: "Model", exact: true }),
    ).toHaveCount(2);
    await panes
      .first()
      .getByRole("textbox", { name: "Message", exact: true })
      .fill("Plan the herb garden");
    await panes
      .first()
      .getByRole("button", { name: "Send message", exact: true })
      .click();
    await expect(
      panes.first().getByRole("button", { name: "Stop response", exact: true }),
    ).toBeVisible();
    await expect(
      panes.first().getByRole("button", { name: "Model", exact: true }),
    ).toBeEnabled();
    await panes
      .last()
      .getByRole("textbox", { name: "Message", exact: true })
      .fill("Plan a quiet reading weekend");
    await panes
      .last()
      .getByRole("button", { name: "Model", exact: true })
      .click();
    await page
      .getByRole("menu")
      .locator('[role="menuitemradio"][data-choice="gpt-4.1"]')
      .click();
    await expect(
      panes.last().getByRole("button", { name: "Model", exact: true }),
    ).toHaveAttribute("aria-description", /gpt-4\.1/u);
    await expect(
      panes.first().getByRole("button", { name: "Model", exact: true }),
    ).toHaveAttribute("aria-description", /gpt-5\.4/u);
    await expect(
      panes.last().getByRole("textbox", { name: "Message", exact: true }),
    ).toHaveValue("Plan a quiet reading weekend");
    await expect
      .poll(() =>
        page.evaluate(() => typeof Reflect.get(window, "__finishResponse")),
      )
      .toBe("function");
    const calls = await page.evaluate(
      () =>
        Reflect.get(window, "__ipcCalls") as {
          command: string;
          args: {
            conversation?: string;
            model?: string;
          };
        }[],
    );
    expect(await nativeRequests(page)).toHaveLength(1);
    const selection = calls.filter(
      (call) => call.command === "ai_select_conversation_model",
    );
    expect(selection).toHaveLength(0);
    expect(
      calls.filter((call) => call.command === "ai_create_conversation"),
    ).toEqual([]);
    const preview = calls.filter(
      (call) => call.command === "ai_preview_conversation_status",
    );
    expect(preview.at(-1)!.args.model).toBe("gpt-4.1");
    expect(
      calls.filter((call) =>
        ["ai_select_model", "ai_settings_save"].includes(call.command),
      ),
    ).toEqual([]);
    await page.mouse.move(0, 0);
    await expect(page.getByRole("tooltip")).toHaveCount(0);
    await visual.capture("layout.conversation.independent-models");
    await expect
      .poll(() =>
        page.evaluate(() => typeof Reflect.get(window, "__finishResponse")),
      )
      .toBe("function");
    await page.evaluate(() => Reflect.get(window, "__finishResponse")());
    await expect(
      panes.first().getByRole("button", { name: "Stop response", exact: true }),
    ).toHaveCount(0);
  },
);

test(
  "independent file editors survive narrow projection and their arrangement survives restart",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1600, height: 920 });
    await filesFixture(page);
    await page.goto("/");
    await (
      await navigation(page)
    )
      .getByRole("button", { name: "Files", exact: true })
      .click();
    await page.getByRole("button", { name: "Notes", exact: true }).click();
    await page.getByRole("button", { name: "Garden.md", exact: true }).click();
    await (
      await paneOptions(page)
    )
      .getByRole("menuitem", { name: "Add pane to the right", exact: true })
      .click();
    const panes = page.locator(".pane-tile");
    await panes
      .last()
      .getByRole("button", { name: "Files", exact: true })
      .click();
    await panes
      .last()
      .getByRole("button", { name: "Notes", exact: true })
      .click();
    await panes
      .last()
      .getByRole("button", { name: "Reading.md", exact: true })
      .click();
    await expect(
      panes
        .first()
        .getByRole("heading", { name: "A small garden", exact: true }),
    ).toBeVisible();
    await expect(
      panes.last().getByRole("heading", { name: "Reading list", exact: true }),
    ).toBeVisible();
    await panes
      .first()
      .getByRole("button", { name: "File actions", exact: true })
      .click();
    await page
      .getByRole("menuitemradio", { name: "Edit source", exact: true })
      .click();
    await panes
      .first()
      .getByRole("textbox", { name: "Markdown source", exact: true })
      .fill("# A small garden\n\nLavender beside the path.");
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            window.__filesTest.calls
              .filter(
                (call) =>
                  call.operation === "save" && call.path === "Notes/Garden.md",
              )
              .at(-1)?.text,
        ),
      )
      .toBe("# A small garden\n\nLavender beside the path.");
    await expect(
      panes.last().getByRole("heading", { name: "Reading list", exact: true }),
    ).toBeVisible();
    await panes
      .last()
      .getByRole("button", { name: "File actions", exact: true })
      .click();
    await page
      .getByRole("menuitemradio", { name: "Edit source", exact: true })
      .click();
    await panes
      .last()
      .getByRole("textbox", { name: "Markdown source", exact: true })
      .fill("# Reading list\n\nA quiet weekend book.");
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            window.__filesTest.calls
              .filter(
                (call) =>
                  call.operation === "save" && call.path === "Notes/Reading.md",
              )
              .at(-1)?.text,
        ),
      )
      .toBe("# Reading list\n\nA quiet weekend book.");
    const divider = page.getByRole("separator", {
      name: "Resize panes",
      exact: true,
    });
    const originalSize = Number(await divider.getAttribute("aria-valuenow"));
    const canvas = (await page.locator(".layout-canvas").boundingBox())!;
    const available = canvas.width - 10;
    const resized = originalSize + 8;
    await divider.focus();
    await divider.press("ArrowRight");
    await expect(divider).toHaveAttribute("aria-valuenow", String(resized));
    await expect
      .poll(async () => (await stored(page))?.layout.tabs[0]?.layout)
      .toMatchObject({
        kind: "split",
        axis: "row",
        ratio: resized / available,
      });
    const arrangement = (await stored(page))!.layout.tabs[0]!.layout;
    await visual.capture("layout.files.independent-editors");
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(page.locator(".pane-tile:visible")).toHaveCount(1);
    await page
      .getByRole("button", { name: "Collapse file browser", exact: true })
      .click();
    await expect(
      page.getByRole("textbox", { name: "Markdown source", exact: true }),
    ).toHaveValue("# Reading list\n\nA quiet weekend book.");
    await page.locator('.pane-pager [aria-current="true"]').press("ArrowLeft");
    await page
      .getByRole("button", { name: "Collapse file browser", exact: true })
      .click();
    await expect(
      page.getByRole("textbox", { name: "Markdown source", exact: true }),
    ).toHaveValue("# A small garden\n\nLavender beside the path.");
    await page.setViewportSize({ width: 1600, height: 920 });
    await expect(panes).toHaveCount(2);
    await expect(divider).toHaveAttribute("aria-valuenow", String(resized));
    expect((await stored(page))!.layout.tabs[0]!.layout).toEqual(arrangement);
    await rename(page, "Weekend research");
    await expect
      .poll(async () => (await stored(page))?.layout.tabs[0]?.name)
      .toBe("Weekend research");
    await page.reload();
    await expect(
      page.getByRole("tab", { name: "Weekend research", exact: true }),
    ).toBeVisible();
    await expect(panes).toHaveCount(2);
    await expect(divider).toHaveAttribute("aria-valuenow", String(resized));
    await expect(panes.first().locator(".document-location h3")).toHaveText(
      "Garden.md",
    );
    await expect(panes.last().locator(".document-location h3")).toHaveText(
      "Reading.md",
    );
    expect((await stored(page))!.layout.tabs[0]!.layout).toEqual(arrangement);
    await visual.capture("layout.files.restored-arrangement");
    const source = panes
      .first()
      .getByRole("textbox", { name: "Markdown source", exact: true });
    const longSource =
      "# A small garden\n\n" + "Lavender beside the path.\n".repeat(100);
    await source.fill(longSource);
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            window.__filesTest.calls
              .filter(
                (call) =>
                  call.operation === "save" && call.path === "Notes/Garden.md",
              )
              .at(-1)?.text,
        ),
      )
      .toBe(longSource);
    await source.evaluate((element) => {
      element.scrollTop = element.scrollHeight;
      element.dispatchEvent(new Event("scroll"));
    });
    await expect
      .poll(() => source.evaluate((element) => element.scrollTop))
      .toBeGreaterThan(0);
    await expect(source).toBeFocused();
    await expect(panes.first()).toHaveClass(/active/);
    await expect(panes.last()).not.toHaveClass(/active/);
    await visual.capture("layout.files.scrolled-source");
    await panes
      .first()
      .getByRole("button", { name: "File actions", exact: true })
      .click();
    const menu = page.getByRole("menu");
    await expect(menu).toBeVisible();
    await expect(menu).toBeInViewport({ ratio: 1 });
    await expect(
      menu.getByRole("menuitemradio", { name: "Edit source", exact: true }),
    ).toBeChecked();
    await page.keyboard.press("Escape");
    await expect(source).toHaveValue(longSource);
  },
);

test("Files navigation restores each pane's own file and folder state after restart", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1600, height: 920 });
  await filesFixture(page);
  await page.goto("/");
  await (
    await navigation(page)
  )
    .getByRole("button", { name: "Files", exact: true })
    .click();
  const notes = page.getByRole("button", { name: "Notes", exact: true });
  await expect(notes).toHaveAttribute("aria-expanded", "false");
  await notes.click();
  await page.getByRole("button", { name: "Garden.md", exact: true }).click();
  await notes.click();
  await (
    await paneOptions(page)
  )
    .getByRole("menuitem", { name: "Add pane to the right", exact: true })
    .click();
  const panes = page.locator(".pane-tile");
  await panes
    .last()
    .getByRole("button", { name: "Files", exact: true })
    .click();
  await panes
    .last()
    .getByRole("button", { name: "Notes", exact: true })
    .click();
  await panes
    .last()
    .getByRole("button", { name: "Reading.md", exact: true })
    .click();
  await (
    await navigation(page)
  )
    .getByLabel("New chat", { exact: true })
    .click();
  await expect(panes.last().locator(".chat-pane")).toBeVisible();
  await (
    await navigation(page)
  )
    .getByRole("button", { name: "Files", exact: true })
    .click();
  await expect(panes.last().locator(".document-location h3")).toHaveText(
    "Reading.md",
  );
  await expect(panes.first().locator(".document-location h3")).toHaveText(
    "Garden.md",
  );
  await expect(
    panes.first().getByRole("button", { name: "Notes", exact: true }),
  ).toHaveAttribute("aria-expanded", "false");
  await expect(
    panes.last().getByRole("button", { name: "Notes", exact: true }),
  ).toHaveAttribute("aria-expanded", "true");
  await expect
    .poll(async () => {
      const document = await stored(page);
      const pane = document?.layout.tabs[0]?.panes.at(-1);
      return pane?.navigation.entries[pane.navigation.cursor]?.target;
    })
    .toMatchObject({
      kind: "view",
      viewId: "files",
      contentId: "Notes/Reading.md",
    });
  await page.reload();
  await expect(panes).toHaveCount(2);
  await expect(panes.first().locator(".document-location h3")).toHaveText(
    "Garden.md",
  );
  await expect(panes.last().locator(".document-location h3")).toHaveText(
    "Reading.md",
  );
  await expect(
    panes.first().getByRole("button", { name: "Notes", exact: true }),
  ).toHaveAttribute("aria-expanded", "false");
  await expect(
    panes.last().getByRole("button", { name: "Notes", exact: true }),
  ).toHaveAttribute("aria-expanded", "true");
});

test("a live reference follows a managed move after its old path is reused", async ({
  page,
}) => {
  await filesFixture(page);
  await page.goto("/");
  await expect(page.locator(".topic-window")).toBeVisible();
  await (
    await navigation(page)
  )
    .getByRole("button", { name: "Files", exact: true })
    .click();
  await page.getByRole("button", { name: "Notes", exact: true }).click();
  await page.getByRole("button", { name: "Garden.md", exact: true }).click();
  await page
    .getByRole("button", { name: "New chat with this file", exact: true })
    .click();
  await expect(page.locator(".draft-references")).toContainText("Garden.md");
  await page.evaluate(async () => {
    const workspaceId = window.__filesTest.calls.find(
      (request) => request.operation === "captureReference",
    )!.workspaceId;
    await Reflect.get(window, "__TAURI_INTERNALS__").invoke("files_request", {
      request: {
        operation: "rename",
        workspaceId,
        path: "Notes/Garden.md",
        destination: "Notes/Original.md",
      },
    });
    window.__filesTest.external("Notes/Original.md", "# Original garden");
    window.__filesTest.external("Notes/Garden.md", "# Unrelated replacement");
  });
  await page.locator(".draft-references .reference-open").click();
  await expect(
    page.getByRole("heading", { name: "Original garden", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "Unrelated replacement", exact: true }),
  ).toHaveCount(0);
  const calls = await page.evaluate(
    () => Reflect.get(window, "__ipcCalls") as { command: string }[],
  );
  expect(
    calls.filter((call) => ["ai_begin", "ai_request"].includes(call.command)),
  ).toEqual([]);
});

test(
  "a file opens a referenced chat without sending and the reference returns to its file",
  { tag: "@visual-mobile" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await filesFixture(page, { mobile: true });
    await page.goto("/");
    await expect(page.locator(".topic-window")).toBeVisible();
    await (
      await navigation(page)
    )
      .getByRole("button", { name: "Files", exact: true })
      .click();
    await page.getByRole("button", { name: "Notes", exact: true }).click();
    await page.getByRole("button", { name: "Garden.md", exact: true }).click();
    await page
      .getByRole("button", { name: "New chat with this file", exact: true })
      .click();
    await expect(page.locator(".draft-references")).toContainText("Garden.md");
    await expect(
      page.getByRole("textbox", { name: "Message", exact: true }),
    ).toHaveValue("");
    expect(
      await page.evaluate(() => {
        const calls = Reflect.get(window, "__ipcCalls") as {
          command: string;
          args: { record?: unknown };
        }[];
        return calls.filter(
          (call) =>
            call.command === "ai_create_conversation" ||
            (call.command === "ai_conversation_read" && call.args.record),
        );
      }),
    ).toEqual([]);
    await visual.capture("layout.reference.unsent-chat");
    await page.locator(".draft-references .reference-open").click();
    await expect(
      page.getByRole("heading", { name: "A small garden", exact: true }),
    ).toBeVisible();
    await visual.capture("layout.reference.opened-file");
    await page
      .getByRole("button", { name: "Back in this pane", exact: true })
      .click();
    await expect(page.locator(".view-chooser")).toBeVisible();
    await expect(page.locator(".draft-references")).toHaveCount(0);
    const calls = await page.evaluate(
      () => Reflect.get(window, "__ipcCalls") as { command: string }[],
    );
    expect(
      calls.filter((call) => call.command === "ai_create_conversation"),
    ).toHaveLength(0);
    expect(
      calls.filter((call) => ["ai_begin", "ai_request"].includes(call.command)),
    ).toEqual([]);
  },
);

test("dragging tabs changes their saved order without switching the active tab", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 920 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await rename(page, "Notes");
  await newTab(page);
  await rename(page, "Projects");
  await newTab(page);
  await rename(page, "Inbox");
  const tabs = page.locator(".topic-tabs").getByRole("tab");
  const notes = page.getByRole("tab", { name: "Notes", exact: true });
  const inbox = page.getByRole("tab", { name: "Inbox", exact: true });
  await notes.dragTo(inbox, {
    targetPosition: { x: (await inbox.boundingBox())!.width - 5, y: 15 },
  });
  await expect(tabs).toHaveText(["Projects", "Inbox", "Notes"]);
  await expect(inbox).toHaveAttribute("aria-selected", "true");
  await expect
    .poll(async () => (await stored(page))?.layout.tabs.map((tab) => tab.name))
    .toEqual(["Projects", "Inbox", "Notes"]);
  await page.reload();
  await expect(tabs).toHaveText(["Projects", "Inbox", "Notes"]);
  await expect(inbox).toHaveAttribute("aria-selected", "true");

  await notes.dragTo(page.getByRole("tab", { name: "Projects", exact: true }), {
    targetPosition: { x: 5, y: 15 },
  });
  await expect(tabs).toHaveText(["Notes", "Projects", "Inbox"]);
});

test("the tab overview button follows strip overflow rather than clipped titles", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 920 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  const longTitle =
    "Seasonal garden observations and preparations for next spring";
  await rename(page, longTitle);
  const overview = page.getByRole("button", { name: "All tabs", exact: true });
  const label = page
    .locator(".topic-tab.selected .topic-tab-select > span")
    .first();
  expect(
    await label.evaluate((node) => node.scrollWidth > node.clientWidth),
  ).toBe(true);
  await expect(overview).toHaveCount(0);
  for (let index = 0; index < 2; index++) {
    await newTab(page);
    await rename(page, `${longTitle} · ${index + 1}`);
  }
  await expect(overview).toHaveCount(0);
  await page.setViewportSize({ width: 700, height: 920 });
  await expect(overview).toBeVisible();
  await overview.click();
  const dialog = page.getByRole("dialog", { name: "All tabs", exact: true });
  await expect(dialog.locator(".tab-sheet-row")).toHaveCount(3);
  await page.keyboard.press("Escape");
  await expect(overview).toBeFocused();
  await page.setViewportSize({ width: 1440, height: 920 });
  await expect(overview).toHaveCount(0);
  await expect(
    page.locator('.topic-tab-select[aria-selected="true"]'),
  ).toBeFocused();
  await page.setViewportSize({ width: 700, height: 920 });
  await expect(overview).toBeVisible();
  await closeTab(page);
  await closeTab(page);
  await expect(overview).toHaveCount(0);
  await expect
    .poll(async () => (await stored(page))?.layout.tabs.map((tab) => tab.name))
    .toEqual([longTitle]);
  await page.reload();
  await expect(
    page.getByRole("tab", { name: longTitle, exact: true }),
  ).toBeVisible();
  await expect(overview).toHaveCount(0);
});

for (const viewport of [
  { width: 1440, height: 920 },
  { width: 390, height: 844 },
  { width: 320, height: 540 },
]) {
  test(
    `tab overview keeps rows and actions compact at ${viewport.width}px`,
    { tag: viewport.width < 600 ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual }, info) => {
      let next = 0;
      const id = () => `overview-${++next}`;
      let layout = emptyLayout();
      const longTitle =
        "Community garden plans, seasonal observations and preparations for next spring";
      const weekTitle = "Garden tasks and appointments for the coming week";
      const filesTitle = "Garden files, planting guides and reference material";
      for (const name of [longTitle, weekTitle, filesTitle]) {
        layout = reduceLayout(layout, { type: "new-tab" }, id);
        layout = reduceLayout(
          layout,
          { type: "rename-tab", tabId: layout.activeTabId!, name },
          id,
        );
      }
      const tabId = layout.tabs[0]!.id;
      layout = reduceLayout(layout, { type: "select-tab", tabId }, id);
      layout = reduceLayout(
        layout,
        {
          type: "split",
          tabId,
          paneId: layout.tabs[0]!.activePaneId,
          edge: "right",
        },
        id,
      );
      await page.setViewportSize({ width: 700, height: viewport.height });
      await workspaceFixture(
        page,
        { ...shellState, mobile: viewport.width < 600 },
        {
          layout: {
            records: {
              garden: {
                revision: "overview-layout",
                data: { version: 1, layout, pinnedViews: ["files"] },
              },
            },
          },
        },
      );
      await page.goto("/");
      const trigger = page.locator(
        viewport.width < 600 ? ".mobile-tab-trigger" : ".all-tabs",
      );
      await trigger.click();
      await page.setViewportSize(viewport);
      const overview = page.getByRole("dialog", {
        name: "All tabs",
        exact: true,
      });
      await expect(overview.locator(".tab-sheet-row")).toHaveCount(3);
      await expect(overview.locator('[aria-current="true"]')).toBeFocused();
      await expect(
        overview.getByRole("heading", { name: "All tabs", exact: true }),
      ).toHaveCSS("font-size", "20px");
      await expect(overview.locator(".tab-sheet-title").first()).toHaveCSS(
        "font-size",
        "14px",
      );
      await expect(overview.locator(".tab-sheet-title").first()).toHaveCSS(
        "font-weight",
        "600",
      );
      await expect(overview.locator(".tab-sheet-current")).toBeVisible();
      await expect(
        overview.getByRole("button", {
          name: "Reopen closed tab",
          exact: true,
        }),
      ).toHaveCount(0);
      expect(
        await overview.evaluate((node) => node.scrollWidth <= node.clientWidth),
      ).toBe(true);
      await visual.capture("layout.tabs.overview");
      await page.screenshot({ path: info.outputPath("all-tabs-overview.png") });
      for (const title of [weekTitle, filesTitle]) {
        await overview
          .getByRole("button", { name: `Tab options: ${title}`, exact: true })
          .click();
        await overview
          .getByRole("menuitem", { name: "Close tab", exact: true })
          .click();
      }
      await expect(overview.locator(".tab-sheet-row")).toHaveCount(1);
      const row = (await overview.locator(".tab-sheet-row").boundingBox())!;
      const header = (await overview
        .locator(".situate-dialog__header")
        .boundingBox())!;
      expect(row.y - header.y - header.height).toBeCloseTo(16, 0);
      expect(row.height).toBeLessThan(110);
      const title = (await overview.locator(".tab-sheet-title").boundingBox())!;
      const meta = (await overview.locator(".tab-sheet-meta").boundingBox())!;
      expect(meta.x).toBeCloseTo(title.x, 1);
      const reopen = overview.getByRole("button", {
        name: "Reopen closed tab",
        exact: true,
      });
      await expect(reopen).toBeVisible();
      expect((await reopen.boundingBox())!.y).toBeGreaterThan(
        row.y + row.height,
      );
      expect(
        await overview.evaluate((node) => node.scrollWidth <= node.clientWidth),
      ).toBe(true);
      await visual.capture("layout.tabs.overview-sparse");
      await page.screenshot({ path: info.outputPath("all-tabs-sparse.png") });
      await reopen.click();
      await expect(overview).not.toBeVisible();
      await expect
        .poll(async () => {
          const document = await stored(page);
          return document?.layout.tabs.find(
            (tab) => tab.id === document.layout.activeTabId,
          )?.name;
        })
        .toBe(filesTitle);
    },
  );
}

for (const viewport of [
  { width: 1440, height: 920 },
  { width: 390, height: 844 },
  { width: 320, height: 540 },
]) {
  test(
    `tabs rename, close and reopen with their pane arrangement at ${viewport.width}px`,
    { tag: viewport.width < 600 ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual, visualEnabled }) => {
      const advanceSave = await layoutSaveClock(page, visualEnabled);
      await page.setViewportSize(viewport);
      await workspaceFixture(page, {
        ...shellState,
        mobile: viewport.width < 600,
      });
      await page.goto("/");
      await expect(
        page.getByRole("textbox", { name: "Message", exact: true }),
      ).toBeVisible();
      await newTab(page);
      await expect(
        page.getByRole("region", { name: "Open a view", exact: true }),
      ).toBeVisible();
      const chooser = page.locator(".view-chooser");
      await expect(
        chooser.getByRole("heading", {
          name: "What would you like here?",
          exact: true,
        }),
      ).toBeVisible();
      await expect(
        chooser.getByRole("heading", { name: "Pinned views", exact: true }),
      ).toBeVisible();
      await expect(
        chooser.getByRole("button", { name: "Files", exact: true }),
      ).toBeVisible();
      const frame = (await chooser.boundingBox())!;
      const content = (await chooser
        .locator(".chooser-content")
        .boundingBox())!;
      expect(
        Math.abs(content.x + content.width / 2 - frame.x - frame.width / 2),
      ).toBeLessThan(2);
      expect(
        Math.abs(content.y + content.height / 2 - frame.y - frame.height / 2),
      ).toBeLessThan(2);
      await visual.capture("layout.tabs.empty-topic");
      await chooser
        .getByRole("button", { name: "All views", exact: true })
        .click();
      await expect(
        chooser.getByRole("heading", { name: "All views", exact: true }),
      ).toBeVisible();
      await chooser
        .getByRole("button", { name: "Unpin Files", exact: true })
        .click();
      await advanceSave();
      await expect
        .poll(async () => (await stored(page))?.pinnedViews)
        .toEqual([]);
      await visual.capture("layout.tabs.all-views");
      await chooser.getByRole("button", { name: "Back", exact: true }).click();
      await expect(
        chooser.getByText("No pinned views yet.", { exact: true }),
      ).toBeVisible();
      await expect(
        chooser.getByRole("button", { name: "New chat", exact: true }),
      ).toBeVisible();
      await visual.capture("layout.tabs.no-pinned-views");
      await chooser
        .getByRole("button", { name: "All views", exact: true })
        .click();
      await chooser
        .getByRole("button", { name: "Pin Files", exact: true })
        .click();
      await chooser.getByRole("button", { name: "Back", exact: true }).click();
      await expect(
        chooser.getByRole("button", { name: "Files", exact: true }),
      ).toBeVisible();
      await page.locator(".tab-header .tab-actions-trigger").click();
      await expect(
        page.getByRole("menuitem", {
          name: viewport.width < 600 ? "Close tab" : "Close all tabs",
          exact: true,
        }),
      ).toBeVisible();
      await visual.capture("layout.tabs.close-menu");
      await page.keyboard.press("Escape");
      await rename(page, "Reading and weekend plans with a long topic name");
      await (
        await paneOptions(page)
      )
        .getByRole("menuitem", { name: "Add pane below", exact: true })
        .click();
      const split =
        viewport.width < 600
          ? page.locator(".pane-pager")
          : page.locator('[role="separator"][aria-orientation="horizontal"]');
      await expect(split).toBeVisible();
      await advanceSave();
      await expect
        .poll(async () => (await stored(page))?.layout.tabs[1]?.panes.length)
        .toBe(2);
      const before = (await stored(page))!.layout.tabs[1]!;
      if (viewport.width >= 600) {
        await page.locator(".pane-title").last().hover();
        await expect(
          page.getByRole("tooltip").filter({ hasText: /^New tab$/u }),
        ).toBeVisible();
      }
      await visual.capture("layout.tabs.named-split-topic");
      await closeTab(page);
      await expect(
        page.getByRole("textbox", { name: "Message", exact: true }),
      ).toBeVisible();
      await page.locator(".tab-header .tab-actions-trigger").click();
      await expect(
        page.getByRole("menuitem", { name: "Reopen closed tab", exact: true }),
      ).toBeVisible();
      await visual.capture("layout.tabs.reopen-menu");
      await page
        .getByRole("menuitem", { name: "Reopen closed tab", exact: true })
        .click();
      await expect(split).toBeVisible();
      await advanceSave();
      await expect
        .poll(async () => (await stored(page))?.layout.tabs[1])
        .toEqual(before);
      await closeTab(page);
      await expect(page.getByRole("tab")).toHaveCount(1);
      await closeTab(page);
      await expect(
        page.getByRole("heading", {
          name: "What would you like here?",
          exact: true,
        }),
      ).toBeVisible();
      const remainingTab = page.getByRole("tab", {
        name: "New tab",
        exact: true,
      });
      await expect(remainingTab).toBeVisible();
      await page.mouse.move(0, 0);
      await remainingTab.focus();
      await expect(remainingTab).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(page.getByRole("tooltip")).toHaveCount(0);
      await visual.capture("layout.tabs.empty-after-close");
      await page.locator(".tab-header .tab-actions-trigger").click();
      await expect(
        page.getByRole("menuitem", { name: "Reopen closed tab", exact: true }),
      ).toBeVisible();
    },
  );
}

for (const width of [1440, 390]) {
  test(
    `an unreadable saved layout is preserved until a successful reload at ${width}px`,
    { tag: width < 600 ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual }) => {
      await page.setViewportSize({ width, height: 920 });
      const unreadable = {
        revision: "unreadable-1",
        data: {
          version: 99,
          layout: { original: "Keep this data" },
          pinnedViews: [],
        },
      };
      await workspaceFixture(page, shellState, {
        layout: { records: { garden: unreadable } },
      });
      await page.goto("/");
      const error = page.getByRole("region", {
        name: "Workspace could not be opened",
        exact: true,
      });
      await expect(error).toBeVisible();
      await expect(error.getByRole("heading")).toBeFocused();
      await expect(error).toContainText(
        "This layout was saved by an unsupported version of Situate.",
      );
      await expect(
        page.locator("dialog.error-dialog, .layout-notice"),
      ).toHaveCount(0);
      await expect(page.locator(".topic-window")).toHaveCount(0);
      expect(
        await page.evaluate(() => window.__layoutTest.stored("garden")),
      ).toEqual(unreadable);
      expect(
        await page.evaluate(() =>
          Reflect.get(window, "__ipcCalls").filter(
            (call: { command: string }) => call.command === "layout_save",
          ),
        ),
      ).toEqual([]);
      await visual.capture("layout.storage.unreadable");
      await page.keyboard.press("Escape");
      await expect(error).toBeVisible();
      await error
        .getByRole("button", { name: "Try again", exact: true })
        .click();
      await expect(error).toBeVisible();
      expect(
        await page.evaluate(() => window.__layoutTest.stored("garden")),
      ).toEqual(unreadable);
      await error
        .getByRole("button", { name: "Return to workspaces", exact: true })
        .click();
      const entry = page.locator(".workspace-entry");
      await expect(entry).toBeVisible();
      await visual.capture("layout.storage.workspace-exit");
      expect(
        await page.evaluate(() => window.__layoutTest.stored("garden")),
      ).toEqual(unreadable);
      expect(
        await page.evaluate(() =>
          Reflect.get(window, "__ipcCalls").filter(
            (call: { command: string }) => call.command === "layout_save",
          ),
        ),
      ).toEqual([]);
      await entry.getByRole("button", { name: /^Garden/ }).click();
      await expect(error).toBeVisible();
      await page.evaluate(() =>
        window.__layoutTest.replace("garden", { revision: null, data: null }),
      );
      await page
        .getByRole("button", { name: "Try again", exact: true })
        .click();
      await expect(page.locator(".view-chooser")).toBeVisible();
      await expect(page.getByRole("alert")).toHaveCount(0);
      await expect(error).toHaveCount(0);
    },
  );
}

test(
  "failed layout saves retain changes and conflict recovery never overwrites another revision",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 920 });
    await workspaceFixture(page, shellState);
    await page.goto("/");
    await expect
      .poll(async () => (await stored(page))?.layout.tabs.length)
      .toBe(1);
    await expect(page.getByRole("tab")).toHaveCount(1);
    await page.evaluate(() =>
      window.__layoutTest.failSave("native.layout.storage.failed"),
    );
    await newTab(page);
    const error = page.getByRole("dialog", {
      name: "Action could not be completed",
      exact: true,
    });
    await expect(error).toBeVisible();
    await expect(error).toContainText(
      "The workspace layout could not be read or saved.",
    );
    await expect(page.getByRole("tab")).toHaveCount(2);
    expect((await stored(page))!.layout.tabs).toHaveLength(1);
    await visual.capture("layout.storage.save-failed");
    await error.getByRole("button", { name: "Dismiss", exact: true }).click();
    await expect(error).not.toBeVisible();
    await expect(page.locator(".layout-notice")).toHaveText("Review error");
    await expect(page.getByRole("tab")).toHaveCount(2);
    await visual.capture("layout.storage.save-failed-dismissed");
    await page
      .getByRole("button", { name: "Review error", exact: true })
      .click();
    await expect(error).toBeVisible();
    await page.evaluate(() => window.__layoutTest.failSave(null));
    await page.getByRole("button", { name: "Try again", exact: true }).click();
    await expect
      .poll(async () => (await stored(page))?.layout.tabs.length)
      .toBe(2);
    await expect(page.getByRole("alert")).toHaveCount(0);
    const saved = (await stored(page))!;
    const external: Document = {
      ...saved,
      layout: {
        ...saved.layout,
        tabs: saved.layout.tabs.map((tab, index) =>
          index ? tab : { ...tab, name: "Saved elsewhere" },
        ),
      },
    };
    await page.evaluate(
      (serialized) =>
        window.__layoutTest.replace("garden", {
          revision: "external-revision",
          data: JSON.parse(serialized),
        }),
      JSON.stringify(external),
    );
    await newTab(page);
    await expect(page.getByRole("alert")).toContainText(
      "The workspace layout changed. Reload it before saving again.",
    );
    expect((await stored(page))!.layout.tabs).toHaveLength(2);
    await page.getByRole("button", { name: "Try again", exact: true }).click();
    await expect(page.getByRole("alert")).toContainText(
      "The saved layout changed elsewhere.",
    );
    await page
      .getByRole("button", { name: "Use saved layout", exact: true })
      .click();
    const dialog = page.getByRole("dialog", {
      name: "Reload the saved layout?",
      exact: true,
    });
    await expect(dialog).toContainText(
      "keeps your files and conversation drafts",
    );
    await visual.capture("layout.storage.reload-confirmation");
    await dialog
      .getByRole("button", { name: "Use saved layout", exact: true })
      .click();
    await expect(page.getByRole("tab")).toHaveCount(2);
    await expect(
      page.getByRole("tab", { name: "Saved elsewhere", exact: true }),
    ).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);
    expect(await stored(page)).toEqual(external);
    await page.reload();
    await expect(
      page.getByRole("tab", { name: "Saved elsewhere", exact: true }),
    ).toBeVisible();
    await expect(page.getByRole("tab")).toHaveCount(2);
  },
);
