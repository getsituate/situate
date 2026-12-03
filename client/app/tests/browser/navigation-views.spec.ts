import { en, de } from "@situate/localization";
import { expect, test, type Page } from "./test";
import { emptyLayout } from "../../src/layout/model";
import { shellState, workspaceFixture } from "./workspace-fixture";

const views = [
  { id: "garden-tools:calendar", title: "Calendar", icon: "calendar" },
  { id: "garden-tools:tasks", title: "Tasks", icon: "tasks" },
  { id: "garden-tools:notes", title: "Garden notes", icon: "notes" },
  { id: "garden-tools:reading", title: "Reading list", icon: "notes" },
  { id: "garden-tools:review", title: "Weekly review", icon: "tasks" },
];
const manifest = {
  schemaVersion: 3,
  id: "garden-tools",
  name: "Garden tools",
  description: "Views for a personal garden project.",
  uiEntry: "ui.js",
  skills: [],
  platforms: ["macos", "ios"] as ("macos" | "ios")[],
};
const entry = `export default host => ({
  views: ${JSON.stringify(views)}.map(view => ({
    ...view,
    title: () => view.title,
    component: host.vue.defineComponent({
      setup: () => () => host.vue.h('h1', {'data-localization-content': 'user'}, view.title),
    }),
  })),
});`;

async function storedPins(page: Page) {
  return page.evaluate(async () => {
    const data = (await window.__layoutTest.stored("garden")).data;
    return (data as { pinnedViews: string[] } | null)?.pinnedViews;
  });
}

test("a workspace without a saved layout offers Files without pinning it", async ({
  page,
}) => {
  await workspaceFixture(page, shellState, { layout: {} });
  await page.goto("/");
  const chooser = page.locator(".view-chooser");
  await expect(
    chooser.getByText("No pinned views yet.", { exact: true }),
  ).toBeVisible();
  await expect.poll(() => storedPins(page)).toEqual([]);
  await chooser.getByRole("button", { name: "All views", exact: true }).click();
  await expect(
    chooser.getByRole("button", { name: "Pin Files", exact: true }),
  ).toHaveAttribute("aria-pressed", "false");
  await chooser.getByRole("button", { name: "Files", exact: true }).click();
  await expect(page.locator(".browser-header")).toContainText("Files");
});

test.use({ localizationMode: "real" });

for (const locale of ["en", "de"] as const) {
  test.describe(locale, () => {
    test.use({
      locale: locale === "de" ? "de-DE" : "en-US",
      localizationMode: "real",
    });
    const copy = locale === "de" ? de : en;
    const pinLabel = (title: string, pinned = false) =>
      copy[pinned ? "layoutHost.unpin" : "layoutHost.pin"].replace(
        "{title}",
        title,
      );
    async function navigation(page: Page) {
      const sidebar = page.getByRole("navigation", {
        name: copy["navigation.workspaceNavigation"],
        exact: true,
      });
      const open = page.getByRole("button", {
        name: copy["navigation.openNavigation"],
        exact: true,
      });
      await expect
        .poll(
          async () => (await sidebar.isVisible()) || (await open.isVisible()),
        )
        .toBe(true);
      if (!(await sidebar.isVisible())) await open.click();
      await expect(sidebar).toBeVisible();
      return sidebar;
    }
    async function setup(page: Page, mobile = false) {
      await workspaceFixture(
        page,
        { ...shellState, mobile },
        {
          localization: {
            language: locale,
            formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
            writable: true,
          },
          installedPlugins: [
            { id: manifest.id, enabled: true, error: null, manifest },
          ],
          pluginSources: {
            [manifest.id]: {
              manifest,
              serviceEntry: null,
              uiEntry: entry,
              skills: [],
            },
          },
          layout: {
            records: {
              garden: {
                revision: "saved",
                data: {
                  version: 1,
                  layout: emptyLayout(),
                  pinnedViews: ["files"],
                },
              },
            },
          },
        },
      );
      await page.goto("/");
      const sidebar = await navigation(page);
      await expect(
        sidebar.getByRole("button", {
          name: copy["navigation.more"],
          exact: true,
        }),
      ).toBeVisible();
      return sidebar;
    }

    for (const viewport of [
      { width: 1440, height: 920 },
      { width: 390, height: 844 },
    ]) {
      test(
        `view navigation expands and persists pins at ${viewport.width}px`,
        { tag: viewport.width < 600 ? "@visual-mobile" : "@visual-desktop" },
        async ({ page, visual, hasTouch, browserName }, info) => {
          await page.setViewportSize(viewport);
          const sidebar = await setup(page, viewport.width < 600);
          const section = sidebar.getByRole("region", {
            name: copy["navigation.views"],
            exact: true,
          });
          const list = section.getByRole("list");
          const destinations = list.locator(".nav-destination");
          const more = section.getByRole("button", {
            name: copy["navigation.more"],
            exact: true,
          });
          const less = section.getByRole("button", {
            name: copy["navigation.less"],
            exact: true,
          });
          await expect(more).toHaveAttribute("aria-expanded", "false");
          await expect(list).toHaveCount(1);
          const listId = (await list.getAttribute("id"))!;
          await expect(more).toHaveAttribute("aria-controls", listId);
          await expect(destinations).toHaveText([copy["navigation.files"]]);
          const filesPin = sidebar.getByRole("button", {
            name: pinLabel(copy["navigation.files"], true),
            exact: true,
          });
          await expect(filesPin).toHaveAttribute("aria-pressed", "true");
          expect(
            await filesPin
              .locator("svg")
              .evaluate((node) => getComputedStyle(node).fill),
          ).not.toBe("none");
          await expect(filesPin).toHaveCSS("opacity", hasTouch ? "1" : "0");
          if (!hasTouch) {
            await sidebar
              .getByRole("button", {
                name: copy["navigation.files"],
                exact: true,
              })
              .hover();
            await expect(filesPin).toHaveCSS("opacity", "1");
            await page.mouse.move(0, 0);
            await expect(filesPin).toHaveCSS("opacity", "0");
          }
          await visual.capture("navigation.views.collapsed");
          if (!hasTouch) {
            const tab =
              process.platform === "darwin" && browserName === "webkit"
                ? "Alt+Tab"
                : "Tab";
            await sidebar
              .getByRole("button", {
                name: copy["navigation.files"],
                exact: true,
              })
              .press(tab);
            await expect(filesPin).toBeFocused();
            await expect(filesPin).toHaveCSS("opacity", "1");
          }
          await more.focus();
          await more.press("Enter");
          await expect(less).toBeFocused();
          await expect(less).toHaveAttribute("aria-expanded", "true");
          await expect(less).toHaveAttribute("aria-controls", listId);
          await expect(destinations).toHaveText([
            copy["navigation.files"],
            copy["documents.title"],
            copy["scheduling.title"],
            ...views.map((view) => view.title),
          ]);
          const calendarPin = list.getByRole("button", {
            name: pinLabel("Calendar"),
            exact: true,
          });
          await expect(calendarPin).toHaveAttribute("aria-pressed", "false");
          await expect(calendarPin).toHaveCSS("opacity", hasTouch ? "1" : "0");
          await expect(calendarPin.locator("svg")).toHaveCSS("fill", "none");
          await visual.capture("navigation.views.expanded");
          await page.screenshot({
            path: info.outputPath("views-expanded.png"),
          });
          await less.press("Space");
          await expect(more).toBeFocused();
          await expect(more).toHaveAttribute("aria-expanded", "false");
          await expect(destinations).toHaveText([copy["navigation.files"]]);
          await more.click();
          await list
            .getByRole("button", { name: "Calendar", exact: true })
            .hover();
          await calendarPin.click();
          await expect(
            sidebar.getByRole("button", {
              name: pinLabel("Calendar", true),
              exact: true,
            }),
          ).toBeFocused();
          await expect
            .poll(() => storedPins(page))
            .toEqual(["files", "garden-tools:calendar"]);
          await page.reload();
          await navigation(page);
          await expect(
            sidebar.getByRole("button", {
              name: pinLabel("Calendar", true),
              exact: true,
            }),
          ).toBeVisible();
          await expect(more).toHaveAttribute("aria-expanded", "false");
          await more.click();
          for (const title of [
            copy["documents.title"],
            copy["scheduling.title"],
            ...views.slice(1).map((view) => view.title),
          ]) {
            await list
              .getByRole("button", { name: title, exact: true })
              .hover();
            await list
              .getByRole("button", { name: pinLabel(title), exact: true })
              .click();
          }
          await expect(more.or(less)).toHaveCount(0);
          await expect(destinations).toHaveCount(8);
          await expect(
            sidebar.getByRole("button", {
              name: pinLabel("Weekly review", true),
              exact: true,
            }),
          ).toBeFocused();
          await visual.capture("navigation.views.all-pinned");
          await sidebar
            .getByRole("button", { name: "Calendar", exact: true })
            .hover();
          await sidebar
            .getByRole("button", {
              name: pinLabel("Calendar", true),
              exact: true,
            })
            .click();
          await expect(less).toHaveAttribute("aria-expanded", "true");
          await expect(
            sidebar.getByRole("button", {
              name: pinLabel("Calendar"),
              exact: true,
            }),
          ).toBeFocused();
          for (const title of [
            copy["navigation.files"],
            copy["documents.title"],
            copy["scheduling.title"],
            ...views.slice(1).map((view) => view.title),
          ]) {
            await sidebar
              .getByRole("button", { name: title, exact: true })
              .hover();
            await sidebar
              .getByRole("button", { name: pinLabel(title, true), exact: true })
              .click();
          }
          await expect(more.or(less)).toHaveCount(0);
          await expect(destinations).toHaveCount(8);
          await expect(
            list.locator(".view-pin[aria-pressed=true]"),
          ).toHaveCount(0);
          await expect.poll(() => storedPins(page)).toEqual([]);
          await page.mouse.move(0, 0);
          await sidebar.evaluate((navigation) => {
            navigation.querySelector<HTMLElement>(".view-pin:focus")?.blur();
          });
          await expect(page.getByRole("tooltip")).toHaveCount(0);
          await visual.capture("navigation.views.no-pins");
          await sidebar
            .getByRole("button", { name: "Calendar", exact: true })
            .click();
          await expect(
            page.getByRole("heading", { name: "Calendar", exact: true }),
          ).toBeVisible();
          if (viewport.width < 600) await expect(sidebar).not.toBeVisible();
        },
      );
    }

    test("collapsing the sidebar list leaves an unpinned view open", async ({
      page,
    }) => {
      const sidebar = await setup(page);
      await sidebar
        .getByRole("button", { name: copy["navigation.more"], exact: true })
        .click();
      const view = sidebar.getByRole("button", {
        name: "Calendar",
        exact: true,
      });
      const heading = page.getByRole("heading", {
        name: "Calendar",
        exact: true,
      });
      await view.click();
      await expect(view).toHaveAttribute("aria-current", "page");
      await expect(heading).toBeVisible();
      await sidebar
        .getByRole("button", { name: copy["navigation.less"], exact: true })
        .click();
      await expect(view).toHaveCount(0);
      await expect(heading).toBeVisible();
    });

    test("navigation icons stay aligned when additional views make the sidebar scroll", async ({
      page,
    }, info) => {
      await page.setViewportSize({ width: 1440, height: 540 });
      const sidebar = await setup(page);
      const scroller = sidebar.locator(".sidebar-content");
      const overflows = () =>
        scroller.evaluate((node) => node.scrollHeight > node.clientHeight);
      expect(await overflows()).toBe(false);
      const controls = [
        sidebar.locator('[data-view-pin="files"]'),
        sidebar.locator(".conversations .section-heading").getByRole("button", {
          name: copy["navigation.newChat"],
          exact: true,
        }),
        sidebar.locator(".more-views svg"),
      ];
      const positions = await Promise.all(
        controls.map(async (control) => (await control.boundingBox())!.x),
      );
      await sidebar.locator(".more-views").click();
      expect(await overflows()).toBe(true);
      for (const [index, control] of controls.entries())
        expect((await control.boundingBox())!.x).toBeCloseTo(
          positions[index]!,
          1,
        );
      await page.screenshot({ path: info.outputPath("views-scrollbar.png") });
      await sidebar.locator(".more-views").click();
      expect(await overflows()).toBe(false);
      for (const [index, control] of controls.entries())
        expect((await control.boundingBox())!.x).toBeCloseTo(
          positions[index]!,
          1,
        );
    });
  });
}
