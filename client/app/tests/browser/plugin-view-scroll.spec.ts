import { emptyLayout, reduceLayout } from "../../src/layout/model";
import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";

const manifest = {
  schemaVersion: 3,
  id: "garden-plan",
  name: "Garden plan",
  description: "Review a planting plan.",
  uiEntry: "ui.js",
  skills: [],
  platforms: ["macos"] as "macos"[],
};
const viewId = `${manifest.id}:main`;
const uiEntry = `export default ({ vue: { h, ref } }) => ({
  views: [{
    id: ${JSON.stringify(viewId)}, title: () => 'Garden plan', icon: 'notes',
    component: { setup() {
      const expanded = ref(false);
      return () => h('div', [
        h('button', { onClick: () => expanded.value = true }, 'Show planting plan'),
        expanded.value && h('section', [
          h('ol', Array.from({ length: 60 }, (_, i) => h('li', 'Garden bed ' + (i + 1)))),
          h('h2', 'End of planting plan'),
        ]),
      ]);
    } },
  }],
});`;

test.use({ localizationMode: "real" });

test("a plugin pane scrolls when its content grows", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 700 });
  let sequence = 0;
  const nextId = () => `garden-${++sequence}`;
  const tabLayout = reduceLayout(emptyLayout(), { type: "new-tab" }, nextId);
  const tab = tabLayout.tabs[0]!;
  const layout = reduceLayout(
    tabLayout,
    { type: "split", tabId: tab.id, paneId: tab.activePaneId, edge: "right" },
    nextId,
  );
  await workspaceFixture(page, shellState, {
    installedPlugins: [
      { id: manifest.id, enabled: true, error: null, manifest },
    ],
    pluginSources: {
      [manifest.id]: { manifest, serviceEntry: null, uiEntry, skills: [] },
    },
    layout: {
      records: {
        garden: {
          revision: "saved",
          data: { version: 1, layout, pinnedViews: [] },
        },
      },
    },
  });
  await page.goto("/");
  await page
    .getByRole("navigation", { name: "Workspace navigation" })
    .getByRole("button", { name: "Garden plan", exact: true })
    .click();
  const pane = page.getByRole("region", {
    name: "Pane: Garden plan",
    exact: true,
  });
  const expand = pane.getByRole("button", { name: "Show planting plan" });
  await expect(expand).toBeInViewport();
  await expand.click();
  const end = pane.getByRole("heading", { name: "End of planting plan" });
  await expect(end).toBeAttached();
  await expect(end).not.toBeInViewport();

  await page.mouse.wheel(0, 2500);
  await expect(end).toBeInViewport();
  await expect(expand).not.toBeInViewport();

  await pane
    .getByRole("group", { name: "Garden plan", exact: true })
    .press("Home");
  await expect(expand).toBeInViewport();
});
