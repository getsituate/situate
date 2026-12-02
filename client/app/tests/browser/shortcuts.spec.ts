import { expect, test, type Page } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

test.use({
  localizationMode: "real",
  userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
});
async function assignShortcut(page: Page, action: string, keys: string) {
  const row = page.getByRole("button", {
    name: `Change shortcut for ${action}`,
    exact: true,
  });
  await row.click();
  await page.getByLabel("Press a key combination", { exact: true }).press(keys);
  await page
    .getByRole("button", { name: "Save shortcut", exact: true })
    .click();
  await expect(row).toContainText("Modified");
}

test("tab move shortcuts are unassigned until configured and stop at the ends", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page
    .getByRole("button", { name: "Keyboard shortcuts", exact: true })
    .click();

  const tabs = page.locator(".topic-tabs").getByRole("tab");
  const settingsTab = page.getByRole("tab", { name: "Settings", exact: true });
  await page
    .locator(".tab-header")
    .getByRole("button", { name: "New tab", exact: true })
    .click();
  await settingsTab.click();

  for (const [direction, key] of [
    ["left", "Control+j"],
    ["right", "Control+k"],
  ]) {
    const row = page.getByRole("button", {
      name: `Change shortcut for Move active tab ${direction}`,
    });
    await expect(row).toHaveAccessibleDescription("Not assigned");
    await row.click();
    await page
      .getByLabel("Press a key combination", { exact: true })
      .press(key!);
    await page
      .getByRole("button", { name: "Save shortcut", exact: true })
      .click();
    await expect(row).toBeFocused();
  }
  await page.keyboard.press("Control+j");
  await expect(tabs).toHaveText(["Settings", "New tab"]);
  await page.keyboard.press("Control+k");
  await expect(tabs).toHaveText(["New tab", "Settings"]);
  await expect(settingsTab).toHaveAttribute("aria-selected", "true");
  await expect(
    page.getByRole("button", {
      name: "Change shortcut for Move active tab right",
    }),
  ).toBeFocused();
  await page.keyboard.press("Control+k");
  await expect(tabs).toHaveText(["New tab", "Settings"]);
  await page.keyboard.press("Control+j");
  await expect(tabs).toHaveText(["Settings", "New tab"]);
});

test("keyboard shortcut settings detect conflicts and change the effective key @visual-desktop", async ({
  page,
  visual,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page
    .getByRole("button", { name: "Keyboard shortcuts", exact: true })
    .click();
  await expect(
    page.getByRole("region", { name: "Panes", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Change shortcut for Split above" }),
  ).toHaveAccessibleDescription("Ctrl + Alt + Shift + Up arrow");
  await expect(
    page.getByRole("button", { name: "Change shortcut for Split below" }),
  ).toHaveAccessibleDescription("Ctrl + Alt + Shift + Down arrow");
  await expect(
    page.getByRole("button", { name: "Change shortcut for Close tab" }),
  ).toHaveAccessibleDescription("Not assigned");
  await expect(
    page.getByRole("button", {
      name: "Change shortcut for Close active view",
      exact: true,
    }),
  ).toHaveAccessibleDescription("Ctrl + Shift + W");
  await expect(
    page.getByRole("button", {
      name: "Change shortcut for Close pane",
      exact: true,
    }),
  ).toHaveAccessibleDescription("Ctrl + W");
  await expect(
    page.getByRole("button", {
      name: "Change shortcut for Reopen closed tab",
      exact: true,
    }),
  ).toHaveAccessibleDescription("Ctrl + Shift + T");
  await expect(
    page.getByRole("button", { name: "Change shortcut for New chat" }),
  ).toHaveAccessibleDescription("Ctrl + N");
  await expect(
    page.getByRole("button", {
      name: "Change shortcut for Settings",
      exact: true,
    }),
  ).toHaveAccessibleDescription("Ctrl + ,");
  await expect(
    page.getByRole("button", {
      name: "Change shortcut for Maximize or restore pane",
      exact: true,
    }),
  ).toHaveAccessibleDescription("Ctrl + Shift + Enter");
  for (const action of ["Files", "Documents", "Plugins"]) {
    await expect(
      page.getByRole("button", {
        name: `Change shortcut for ${action}`,
        exact: true,
      }),
    ).toHaveAccessibleDescription("Not assigned");
  }
  await visual.capture("settings.shortcuts.list");
  const info = page.getByRole("button", { name: "About keyboard shortcuts" });
  await info.press("Enter");
  await expect(
    page.getByText(
      "Changes to keyboard shortcuts apply only to this workspace and operating system.",
    ),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(info).toBeFocused();
  const search = page.getByRole("searchbox");
  await search.fill("split right");
  await expect(
    page.getByRole("region", { name: "Tabs", exact: true }),
  ).toHaveCount(0);
  const row = page.getByRole("button", {
    name: "Change shortcut for Split right",
  });
  await row.press("Enter");
  const recorder = page.getByLabel("Press a key combination", { exact: true });
  await expect(recorder).toBeFocused();
  await recorder.press("Control+t");
  await page
    .getByRole("button", { name: "Save shortcut", exact: true })
    .click();
  await expect(page.getByRole("alert")).toContainText("New tab");
  await expect(recorder).toBeFocused();
  await visual.capture("settings.shortcuts.conflict");
  await recorder.press("Control+j");
  await page.keyboard.press("Escape");
  await expect(row).toBeFocused();
  await expect(row).not.toContainText("Modified");
  await row.press("Enter");
  await recorder.press("Control+j");
  await page
    .getByRole("button", { name: "Save shortcut", exact: true })
    .click();
  await expect(row).toBeFocused();
  await expect(row).toHaveAccessibleDescription("Ctrl + J. Modified");
  await page.keyboard.press("Control+Alt+Shift+ArrowRight");
  await expect(page.locator(".pane-tile")).toHaveCount(1);
  await page.keyboard.press("Control+j");
  await expect(
    page
      .locator(".pane-tile.active .view-chooser")
      .getByRole("button", { name: "New chat", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("Alt+ArrowLeft");
  await expect(row).toBeVisible();
  await row.press("Enter");
  await page
    .getByRole("button", { name: "Remove shortcut", exact: true })
    .click();
  await page
    .getByRole("button", { name: "Save shortcut", exact: true })
    .click();
  await expect(row).toHaveAccessibleDescription("Not assigned. Modified");
  await row.press("Enter");
  await page.getByRole("button", { name: "Use default", exact: true }).click();
  await page
    .getByRole("button", { name: "Save shortcut", exact: true })
    .click();
  await expect(row).not.toContainText("Modified");
  await page.setViewportSize({ width: 390, height: 700 });
  await expect(row).toBeVisible();
  await expect(search).toHaveValue("split right");
  expect(
    await page
      .locator(".settings-content")
      .evaluate((content) => content.scrollWidth <= content.clientWidth),
  ).toBe(true);
});

test("shows the assigned navigation key and the effective layout shortcuts @visual-desktop", async ({
  page,
  visual,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  const sidebar = page.locator(".desktop-sidebar");
  const files = sidebar.getByRole("button", { name: "Files", exact: true });
  const settings = sidebar.getByRole("button", {
    name: "Settings",
    exact: true,
  });
  await expect(files.locator("kbd")).toHaveCount(0);
  await settings.click();
  const group = page.getByRole("button", {
    name: "Keyboard shortcuts",
    exact: true,
  });
  await group.click();
  await assignShortcut(page, "Files", "Control+j");
  await expect(files).toHaveAttribute("aria-keyshortcuts", "Control+J");
  await expect(files.locator("kbd")).toHaveCount(0);
  await page.keyboard.press("Control+j");
  await expect(files).toHaveAttribute("aria-current", "page");
  await settings.click();
  await expect(settings).toHaveAttribute("aria-current", "page");
  await files.click();
  await expect(files).toHaveAttribute("aria-current", "page");
  await page.mouse.move(0, 0);
  await files.hover();
  await expect(page.getByRole("tooltip").locator("kbd")).toHaveText("Ctrl+J");
  await visual.capture("shortcuts.navigation-and-tooltip");

  const newTab = page
    .getByRole("button", { name: "New tab", exact: true })
    .first();
  await expect(newTab).toHaveAttribute("aria-keyshortcuts", "Control+T");
  await newTab.hover();
  await expect(page.getByRole("tooltip").locator("kbd")).toHaveText("Ctrl+T");
  await page.locator(".surface-pane-actions .pane-options-trigger").click();
  const menu = page.getByRole("menu", { name: "Pane layout", exact: true });
  const split = menu.getByRole("menuitem", {
    name: "Add pane to the right",
    exact: true,
  });
  await expect(split).toHaveAttribute(
    "aria-keyshortcuts",
    "Control+Alt+Shift+ArrowRight",
  );
  await expect(split.locator("kbd")).toHaveText("Ctrl+Alt+Shift+→");
  await visual.capture("shortcuts.pane-menu");
});

test("opens Documents by shortcut and keeps sidebar hints in tooltips", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  const sidebar = page.locator(".desktop-sidebar");
  const settings = sidebar.getByRole("button", {
    name: "Settings",
    exact: true,
  });
  await settings.click();
  await page
    .getByRole("button", { name: "Keyboard shortcuts", exact: true })
    .click();
  await assignShortcut(page, "Settings", "Control+k");
  await assignShortcut(page, "Plugins", "Control+y");
  await assignShortcut(page, "Documents", "Control+u");
  for (const [name, key] of [
    ["Settings", "K"],
    ["Plugins", "Y"],
  ] as const) {
    const button = sidebar.getByRole("button", { name, exact: true });
    await expect(button).toHaveAttribute("aria-keyshortcuts", `Control+${key}`);
    await expect(button.locator("kbd")).toHaveCount(0);
    await button.hover();
    await expect(
      page.getByRole("tooltip", { name, exact: true }).locator("kbd"),
    ).toHaveText(`Ctrl+${key}`);
  }

  await page.keyboard.press("Control+u");
  const documentsPane = page.getByRole("tabpanel", {
    name: "Documents",
    exact: true,
  });
  await expect(documentsPane).toBeVisible();
  await sidebar.getByRole("button", { name: "More", exact: true }).click();
  const documents = sidebar.getByRole("button", {
    name: "Documents",
    exact: true,
  });
  await expect(documents).toHaveAttribute("aria-current", "page");
  await expect(documents).toHaveAttribute("aria-keyshortcuts", "Control+U");
  await expect(documents.locator("kbd")).toHaveCount(0);
  await page.keyboard.press("Tab");
  await documents.focus();
  await expect(
    page
      .getByRole("tooltip", { name: "Documents", exact: true })
      .locator("kbd"),
  ).toHaveText("Ctrl+U");
  await settings.click();
  await expect(documentsPane).not.toBeVisible();
  await documents.click();
  await expect(documentsPane).toBeVisible();
});

test("renames, closes and reopens tabs with assigned and default shortcuts @visual-desktop", async ({
  page,
  visual,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page
    .getByRole("button", { name: "Keyboard shortcuts", exact: true })
    .click();
  await assignShortcut(page, "Rename tab", "Control+j");
  await assignShortcut(page, "Close other tabs", "Control+k");
  await assignShortcut(page, "Close pane", "Control+y");
  await page.keyboard.press("Control+j");
  const dialog = page.getByRole("dialog", { name: "Rename tab" });
  const name = dialog.getByRole("textbox", { name: "Tab name" });
  await expect(name).toBeFocused();
  await name.fill("Research");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(
    page.getByRole("tab", { name: "Research", exact: true }),
  ).toBeVisible();

  await page.keyboard.press("Control+t");
  await expect(page.getByRole("tab")).toHaveCount(2);
  await page.keyboard.press("Control+y");
  await expect(page.getByRole("tab")).toHaveCount(2);
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("tab")).toHaveCount(1);
  await expect(
    page.getByRole("tab", { name: "Research", exact: true }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Tab options", exact: true }).click();
  await expect(
    page
      .getByRole("menuitem", { name: "Reopen closed tab", exact: true })
      .locator("kbd"),
  ).toHaveText("Ctrl+Shift+T");
  await visual.capture("shortcuts.tab-menu");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Control+Shift+t");
  await expect(
    page.getByRole("tab", { name: "Research", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
});

test("a plugin button and its shortcut call the same host action", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const manifest = {
    schemaVersion: 3,
    id: "shortcut-example",
    name: "Shortcut example",
    description: "Open a workspace view.",
    uiEntry: "ui.js",
    skills: [],
  };
  const id = "shortcut-example:main";
  const action = "shortcut-example:settings";
  await workspaceFixture(page, shellState, {
    installedPlugins: [
      { id: manifest.id, enabled: true, error: null, manifest },
    ],
    pluginSources: {
      [manifest.id]: {
        manifest,
        serviceEntry: null,
        skills: [],
        uiEntry: `export default host => ({
          actions: [{
            id: 'settings', title: 'Open workspace preferences',
            shortcut: { defaults: { windows: 'Control+Y' } },
            async run() { await host.actions.run('navigation.settings'); },
          }],
          views: [{
            id: '${id}', title: () => 'Shortcut example', icon: 'folder',
            component: host.vue.defineComponent({
              setup: () => () => host.vue.h(host.ui.SituateButton,
                host.actions.bind('${action}'), () => host.localization.text('navigation.settings')),
            }),
          }],
        });`,
      },
    },
  });
  await page.goto("/");
  const sidebar = page.locator(".desktop-sidebar");
  await sidebar.getByRole("button", { name: "More", exact: true }).click();
  await sidebar
    .getByRole("button", { name: "Shortcut example", exact: true })
    .click();
  const button = page
    .locator(".topic-panel")
    .getByRole("button", { name: "Settings", exact: true });
  await expect(button.locator("kbd")).toHaveText("Ctrl+Y");
  await page.keyboard.press("Control+y");
  const settings = page.getByRole("heading", { name: "Settings", exact: true });
  await expect(settings).toBeVisible();
  await page
    .getByRole("button", { name: "Back in this pane", exact: true })
    .click();
  await button.click();
  await expect(settings).toBeVisible();
});
