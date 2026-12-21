import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";
import type { ScheduleRun } from "../../src/scheduling/model";
import { emptyLayout, reduceLayout } from "../../src/layout/model";
import type { StoredLayout } from "./layout-fixture";

const devices = [
  { id: "local", name: "Studio Mac" },
  { id: "other", name: "Notebook" },
];
const next = Date.parse("2026-11-30T07:00:00Z");
const schedules = [
  {
    plugin: "garden",
    id: "brief",
    title: "Morning brief",
    description: "Checks the garden notes.",
    rule: {
      kind: "weekly",
      time: "08:00",
      timeZone: "Europe/Berlin",
      weekdays: [1],
    },
    paused: false,
    unavailable: false,
    runVersion: "fixture-version",
    allowMultipleDevices: true,
    devices: ["local"],
    next,
    olderRuns: null,
    runs: [
      {
        device: "local",
        position: 0,
        due: Date.parse("2026-11-23T07:00:00Z"),
        status: "skipped",
        conversation: null,
      },
    ],
  },
];

test.use({
  localizationMode: "real",
  locale: "en-US",
  timezoneId: "America/New_York",
});

for (const width of [1280, 375]) {
  test(
    `opens Activity from All views and manages a schedule at ${width}px`,
    { tag: width < 600 ? ["@visual-mobile"] : [] },
    async ({ page, visual }) => {
      await page.setViewportSize({ width, height: 812 });
      await page.clock.setFixedTime(new Date("2026-11-29T17:00:00Z"));
      await workspaceFixture(
        page,
        { ...shellState, mobile: width < 600 },
        {
          layout: {},
          scheduling: {
            snapshot: { currentDevice: "local", devices, schedules },
          },
        },
      );
      await page.goto("/");
      const chooser = page.locator(".view-chooser");
      await chooser
        .getByRole("button", { name: "All views", exact: true })
        .click();
      const pin = chooser.getByRole("button", {
        name: "Pin Activity",
        exact: true,
      });
      await expect(pin).toHaveAttribute("aria-pressed", "false");
      await pin.click();
      await expect(
        chooser.getByRole("button", { name: "Unpin Activity", exact: true }),
      ).toHaveAttribute("aria-pressed", "true");
      await chooser
        .getByRole("button", { name: "Activity", exact: true })
        .click();

      await expect(
        page.getByRole("heading", { name: "Tomorrow Nov 30" }),
      ).toBeVisible();
      const schedule = page.getByRole("button", { name: /Morning brief/ });
      await expect(schedule.locator("time")).toHaveText(/0?2:00/);
      await expect(schedule).toHaveAccessibleDescription(/0?2:00/);
      if (width < 600) await visual.capture("activity.agenda");
      await expect(
        page.getByText("The workspace wasn’t available when the run was due."),
      ).toBeHidden();
      await schedule.click();
      await expect(
        page.getByText(/Mon at 08:00\s?AM · Europe\/Berlin/),
      ).toBeVisible();
      const about = page.getByRole("button", { name: "About this schedule" });
      await about.click();
      await expect(page.getByText("Checks the garden notes.")).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(about).toHaveAttribute("aria-expanded", "false");
      await page.getByRole("button", { name: "Devices", exact: true }).click();
      const deviceForm = page.getByRole("group", { name: "Devices" });
      await expect(deviceForm).toBeFocused();
      if (width < 600) await visual.capture("activity.devices");
      await deviceForm.press("Escape");
      const edit = page.getByRole("button", { name: "Devices", exact: true });
      await expect(edit).toBeFocused();
      await edit.click();
      await deviceForm.getByRole("checkbox", { name: "Notebook" }).check();
      await deviceForm.getByRole("button", { name: "Save" }).click();
      await edit.click();
      await expect(
        deviceForm.getByRole("checkbox", { name: "Notebook" }),
      ).toBeChecked();
      await deviceForm.press("Escape");
      await page.getByRole("button", { name: "Pause schedule" }).click();
      await expect(page.getByText("No upcoming runs")).toBeVisible();
      await expect(schedule).toBeFocused();
      await schedule.click();
      await page.getByRole("button", { name: "Resume schedule" }).click();
      await expect(
        page.getByRole("heading", { name: "Tomorrow Nov 30" }),
      ).toBeVisible();
    },
  );
}

test(
  "centers the Activity agenda in wide and split panes",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.clock.setFixedTime(new Date("2026-11-30T06:00:00Z"));
    const other = {
      ...schedules[0],
      id: "documents",
      title: "Check downloaded documents and prepare a list of items to review",
      next: next + 86_400_000,
      runs: [],
    };
    await workspaceFixture(page, shellState, {
      layout: {},
      scheduling: {
        snapshot: {
          currentDevice: "local",
          devices,
          schedules: [...schedules, other],
        },
      },
    });
    await page.goto("/");
    const chooser = page.locator(".view-chooser");
    await chooser
      .getByRole("button", { name: "All views", exact: true })
      .click();
    await chooser
      .getByRole("button", { name: "Activity", exact: true })
      .click();
    const activity = page.getByRole("region", {
      name: "Activity",
      exact: true,
    });
    const morning = activity.getByRole("button", {
      name: "Morning brief",
      exact: true,
    });
    const documents = activity.getByRole("button", {
      name: other.title,
      exact: true,
    });
    const date = activity.getByRole("heading", { name: "Today Nov 30" });
    const tomorrow = activity.getByRole("heading", { name: "Tomorrow Dec 1" });
    const titleHeading = activity.getByRole("heading", {
      name: "Activity",
      level: 1,
    });
    const calendar = activity.locator("header img");
    const skipped = activity.getByText("Skipped", { exact: true });
    await expect(documents).toBeVisible();
    await expect(date).toHaveAttribute("aria-current", "date");
    await expect(tomorrow).not.toHaveAttribute("aria-current", "date");
    await expect(calendar).toBeVisible();
    await expect(calendar).toHaveAttribute("alt", "");
    async function expectAligned() {
      const [title, heading, first, second, exception] = await Promise.all([
        titleHeading.boundingBox(),
        date.boundingBox(),
        morning.boundingBox(),
        documents.boundingBox(),
        skipped.boundingBox(),
      ]);
      expect(Math.abs(title!.x - heading!.x)).toBeLessThan(1);
      expect(Math.abs(heading!.x - first!.x)).toBeLessThan(1);
      expect(Math.abs(first!.x - second!.x)).toBeLessThan(1);
      expect(Math.abs(second!.x - exception!.x)).toBeLessThan(1);
      expect(exception!.y).toBeGreaterThan(second!.y + second!.height);
      await expectNoHorizontalOverflow();
    }
    async function expectCentered() {
      const [pane, row, image] = await Promise.all([
        activity.boundingBox(),
        morning.boundingBox(),
        calendar.boundingBox(),
      ]);
      const startGap = row!.x - pane!.x;
      const endGap = pane!.x + pane!.width - (row!.x + row!.width);
      expect(Math.abs(startGap - endGap)).toBeLessThan(1);
      expect(
        Math.abs(image!.x + image!.width - (row!.x + row!.width)),
      ).toBeLessThan(1);
    }
    async function expectNoHorizontalOverflow() {
      await expect
        .poll(() =>
          activity.evaluate(
            (element) => element.scrollWidth - element.clientWidth,
          ),
        )
        .toBeLessThanOrEqual(0);
    }
    await expectAligned();
    await expectCentered();
    await visual.capture("activity.agenda");
    await page.setViewportSize({ width: 1920, height: 900 });
    await expectCentered();
    for (const width of [1040, 768, 390, 320]) {
      await page.setViewportSize({ width, height: 812 });
      await expect(page.locator(".desktop-sidebar")).toHaveCount(0);
      await expectAligned();
    }
    const [title, time] = await Promise.all([
      documents.getByText(other.title, { exact: true }).boundingBox(),
      documents.locator("time").boundingBox(),
    ]);
    expect(time!.y).toBeGreaterThan(title!.y);
    expect(Math.abs(time!.x - title!.x)).toBeLessThan(1);
    await page.evaluate(() => {
      document.documentElement.style.fontSize = "200%";
    });
    await expect(calendar).toBeHidden();
    await expectAligned();
    await page.evaluate(() => {
      document.documentElement.dir = "rtl";
    });
    await expectNoHorizontalOverflow();
    await expect(titleHeading).toBeVisible();
    await page.evaluate(() => {
      document.documentElement.style.fontSize = "";
      document.documentElement.removeAttribute("dir");
    });
    await page.setViewportSize({ width: 1440, height: 900 });
    let sequence = 0;
    const nextId = () => `activity-split-${++sequence}`;
    const initial = reduceLayout(
      emptyLayout(),
      { type: "open", target: { kind: "view", viewId: "activity" } },
      nextId,
    );
    const tab = initial.tabs[0]!;
    const split = reduceLayout(
      initial,
      { type: "split", edge: "right", tabId: tab.id, paneId: tab.activePaneId },
      nextId,
    );
    const sideBySide = reduceLayout(
      split,
      {
        type: "open",
        target: { kind: "view", viewId: "plugins" },
        destination: { tabId: tab.id, paneId: split.tabs[0]!.activePaneId },
      },
      nextId,
    );
    const stored: StoredLayout = {
      revision: "activity-split",
      data: { version: 1, layout: sideBySide, pinnedViews: [] },
    };
    await page.evaluate(
      (record) => window.__layoutTest.replace("garden", record),
      stored,
    );
    await page.reload();
    await expect(page.locator(".pane-tile")).toHaveCount(2);
    await expect(
      page.getByRole("heading", { level: 1, name: "Plugins", exact: true }),
    ).toBeVisible();
    expect((await activity.boundingBox())!.width).toBeLessThan(750);
    await expectAligned();
    await expectCentered();
    await visual.capture("activity.split-agenda");
  },
);

test(
  "opens empty Activity without pinning it",
  { tag: "@visual-mobile" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await workspaceFixture(
      page,
      { ...shellState, mobile: true },
      {
        layout: {},
        scheduling: {
          snapshot: { currentDevice: "local", devices, schedules: [] },
        },
      },
    );
    await page.goto("/");
    const chooser = page.locator(".view-chooser");
    await chooser
      .getByRole("button", { name: "All views", exact: true })
      .click();
    await chooser
      .getByRole("button", { name: "Activity", exact: true })
      .click();
    await expect(
      page.getByRole("heading", { name: "No schedules yet" }),
    ).toBeVisible();
    await visual.capture("activity.empty");
    await expect
      .poll(() =>
        page.evaluate(
          async () => (await window.__layoutTest.stored("garden")).data,
        ),
      )
      .toMatchObject({ pinnedViews: [] });
  },
);

test(
  "loads older runs in batches across devices and keeps the list on failure",
  { tag: "@visual-mobile" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.clock.setFixedTime(new Date("2026-11-29T17:00:00Z"));
    const runs = Array.from({ length: 42 }, (_, index): ScheduleRun => ({
      device: index % 2 === 0 ? "local" : "other",
      position: Math.floor((41 - index) / 2),
      due: next - (index + 1) * 60_000,
      status: "completed",
      conversation: null,
    }));
    const first = {
      incarnation: "installed",
      positions: { local: 11, other: 11 },
    };
    const final = {
      incarnation: "installed",
      positions: { local: 1, other: 1 },
    };
    await workspaceFixture(
      page,
      { ...shellState, mobile: true },
      {
        layout: {},
        scheduling: {
          snapshot: {
            currentDevice: "local",
            devices,
            schedules: [
              { ...schedules[0], runs: runs.slice(0, 20), olderRuns: first },
            ],
          },
          historyError: "native.scheduling.storageUnavailable",
          historyPages: [
            {
              before: first,
              page: { runs: runs.slice(20, 40), olderRuns: final },
            },
            { before: final, page: { runs: runs.slice(40), olderRuns: null } },
          ],
        },
      },
    );
    await page.goto("/");
    const chooser = page.locator(".view-chooser");
    await chooser
      .getByRole("button", { name: "All views", exact: true })
      .click();
    await chooser
      .getByRole("button", { name: "Activity", exact: true })
      .click();
    await page.getByRole("button", { name: /Morning brief/ }).click();

    const history = page.locator("details.activity-history");
    const toggle = history.getByText("Run history", { exact: true });
    const entries = history.getByRole("listitem");
    const loadOlder = history.getByRole("button", { name: "Load older runs" });
    await expect(entries).toHaveCount(0);
    await toggle.click();
    await expect(entries).toHaveCount(20);
    await expect(entries.nth(0)).toContainText("Studio Mac");
    await expect(entries.nth(0)).toContainText("2026");
    await expect(entries.nth(1)).toContainText("Notebook");
    await visual.capture("activity.run-history");

    await loadOlder.click();
    const dialog = page.getByRole("dialog");
    await expect(dialog).toContainText(
      "The schedules could not be read or saved safely.",
    );
    await expect(history.locator("li")).toHaveCount(20);
    await visual.capture("activity.history-error");
    await dialog.getByRole("button", { name: "Dismiss" }).click();
    await loadOlder.focus();
    await loadOlder.press("Enter");
    await expect(entries).toHaveCount(40);
    await expect(entries.nth(20)).toBeFocused();
    await loadOlder.click();
    await expect(entries).toHaveCount(42);
    await expect(loadOlder).toHaveCount(0);

    await toggle.click();
    await expect(entries).toHaveCount(0);
    await toggle.click();
    await expect(entries).toHaveCount(20);
    await expect(loadOlder).toBeVisible();
  },
);

for (const paused of [false, true]) {
  test(
    paused
      ? "runs a paused Activity without resuming its schedule"
      : "runs a recurring Activity without changing its next scheduled time",
    { tag: paused ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual }) => {
      await page.setViewportSize(
        paused ? { width: 390, height: 844 } : { width: 1440, height: 900 },
      );
      await page.clock.setFixedTime(new Date("2026-11-29T17:00:00Z"));
      await workspaceFixture(
        page,
        { ...shellState, mobile: paused },
        {
          layout: {},
          scheduling: {
            snapshot: {
              currentDevice: "local",
              devices,
              schedules: [
                { ...schedules[0], paused, next: paused ? null : next },
              ],
            },
          },
        },
      );
      await page.goto("/");
      const chooser = page.locator(".view-chooser");
      await chooser
        .getByRole("button", { name: "All views", exact: true })
        .click();
      await chooser
        .getByRole("button", { name: "Activity", exact: true })
        .click();
      if (paused)
        await page.locator("summary").filter({ hasText: "Paused" }).click();
      const row = page.getByRole("button", {
        name: "Morning brief",
        exact: true,
      });
      const run = page.getByRole("button", { name: "Run now", exact: true });
      await expect(run).toBeHidden();
      await row.click();
      await expect(run).toBeEnabled();
      if (!paused) await expect(row).toHaveAccessibleDescription("02:00 AM");
      await visual.capture(
        paused ? "activity.run-now-paused" : "activity.run-now",
      );

      await run.focus();
      await page.keyboard.down("Enter");
      const running = page.getByRole("button", {
        name: "Running…",
        exact: true,
      });
      await expect(running).toBeDisabled();
      await expect(running).toBeFocused();
      await expect(
        page.locator(".activity-review summary").filter({ hasText: "Skipped" }),
      ).toBeVisible();
      await page.keyboard.down("Enter");
      if (!paused) await visual.capture("activity.run-now-running");
      await page.evaluate(() => Reflect.get(window, "__finishScheduleRun")());
      await expect(run).toBeEnabled();
      await expect(run).toBeFocused();
      await page.keyboard.down("Enter");
      await page.keyboard.up("Enter");
      await expect(run).toBeEnabled();
      if (paused) {
        await expect(
          page.getByText("No upcoming runs", { exact: true }),
        ).toBeVisible();
        await expect(
          page.getByRole("button", { name: "Resume schedule" }),
        ).toBeVisible();
        await expect(row.locator("time")).toHaveCount(0);
      } else {
        await expect(row).toHaveAccessibleDescription("02:00 AM");
      }
      await page.getByText("Run history", { exact: true }).click();
      const entries = page.locator(".activity-history").getByRole("listitem");
      await expect(entries).toHaveCount(2);
      await expect(entries.first()).toContainText("Completed");
      await expect(entries.first()).toContainText("Manually started");
      await expect(entries.last()).toContainText("Skipped");
      await expect(page.getByRole("dialog")).toHaveCount(0);
    },
  );
}

test("keeps focus on Run now when the schedule moves to a later date", async ({
  page,
}) => {
  await page.clock.setFixedTime(new Date("2026-11-29T17:00:00Z"));
  await workspaceFixture(page, shellState, {
    layout: {},
    scheduling: {
      snapshot: { currentDevice: "local", devices, schedules },
      nextAfterRun: Date.parse("2026-12-07T07:00:00Z"),
    },
  });
  await page.goto("/");
  const chooser = page.locator(".view-chooser");
  await chooser.getByRole("button", { name: "All views", exact: true }).click();
  await chooser.getByRole("button", { name: "Activity", exact: true }).click();
  await page
    .getByRole("button", { name: "Morning brief", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Tomorrow Nov 30" }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "Run now", exact: true })
    .press("Enter");
  const nextDay = page.getByRole("region", { name: "Monday Dec 7" });
  const running = nextDay.getByRole("button", {
    name: "Running…",
    exact: true,
  });
  await expect(running).toBeFocused();
  await expect(
    page.getByRole("heading", { name: "Tomorrow Nov 30" }),
  ).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, "__finishScheduleRun")());
  await expect(
    nextDay.getByRole("button", { name: "Run now", exact: true }),
  ).toBeFocused();
});

for (const moved of [true, false]) {
  test(`restores focus after a stale-start error when the old row is ${moved ? "moved" : "no longer visible"}`, async ({
    page,
  }) => {
    await page.clock.setFixedTime(new Date("2026-11-29T17:00:00Z"));
    await workspaceFixture(page, shellState, {
      layout: {},
      scheduling: {
        snapshot: { currentDevice: "local", devices, schedules },
        runError: "native.scheduling.changed",
        nextAfterRun: moved ? Date.parse("2026-12-07T07:00:00Z") : null,
      },
    });
    await page.goto("/");
    const chooser = page.locator(".view-chooser");
    await chooser
      .getByRole("button", { name: "All views", exact: true })
      .click();
    await chooser
      .getByRole("button", { name: "Activity", exact: true })
      .click();
    await page
      .getByRole("button", { name: "Morning brief", exact: true })
      .click();
    await page
      .getByRole("button", { name: "Run now", exact: true })
      .press("Enter");
    const dialog = page.getByRole("dialog", {
      name: "Action could not be completed",
    });
    await expect(dialog).toContainText(
      "This activity changed before it could start.",
    );
    await expect(
      page.getByRole("heading", {
        name: "Tomorrow Nov 30",
        includeHidden: true,
      }),
    ).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(dialog).toBeHidden();
    const target = moved
      ? page
          .getByRole("region", { name: "Monday Dec 7" })
          .getByRole("button", { name: "Run now", exact: true })
      : page.getByRole("heading", { name: "Activity", exact: true });
    await expect(target).toBeFocused();
  });
}

test("shows a rejected start in the standard dialog and identifies schedules on another device", async ({
  page,
}) => {
  const remote = {
    ...schedules[0],
    id: "remote",
    title: "Laptop review",
    devices: ["other"],
  };
  const once = {
    ...schedules[0],
    id: "once",
    title: "One-time review",
    rule: { kind: "once", at: next },
  };
  await workspaceFixture(page, shellState, {
    layout: {},
    scheduling: {
      snapshot: {
        currentDevice: "local",
        devices,
        schedules: [...schedules, remote, once],
      },
      runError: "native.scheduling.alreadyRunning",
    },
  });
  await page.goto("/");
  const chooser = page.locator(".view-chooser");
  await chooser.getByRole("button", { name: "All views", exact: true }).click();
  await chooser.getByRole("button", { name: "Activity", exact: true }).click();
  const run = page.getByRole("button", { name: "Run now", exact: true });
  await page.getByRole("button", { name: remote.title, exact: true }).click();
  await expect(page.getByText("Runs on Notebook.")).toBeVisible();
  await expect(run).toHaveCount(0);
  await page.getByRole("button", { name: once.title, exact: true }).click();
  await expect(run).toHaveCount(0);
  await page
    .getByRole("button", { name: "Morning brief", exact: true })
    .click();
  await run.press("Enter");
  const dialog = page.getByRole("dialog", {
    name: "Action could not be completed",
  });
  await expect(dialog).toContainText(
    "This activity is already running on this device.",
  );
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(run).toBeFocused();
  await page.getByText("Run history", { exact: true }).click();
  await expect(
    page.locator(".activity-history").getByRole("listitem"),
  ).toHaveCount(1);
});

test("keeps a readable schedule usable when other schedule data cannot be read", async ({
  page,
}) => {
  await workspaceFixture(page, shellState, {
    layout: {},
    scheduling: {
      snapshot: {
        currentDevice: "local",
        devices,
        storageUnavailable: true,
        schedules: [{ ...schedules[0], runs: [], historyUnavailable: true }],
      },
    },
  });
  await page.goto("/");
  const chooser = page.locator(".view-chooser");
  await chooser.getByRole("button", { name: "All views", exact: true }).click();
  await chooser.getByRole("button", { name: "Activity", exact: true }).click();
  const notice = page.getByRole("dialog", {
    name: "Some schedules couldn’t be loaded",
  });
  await expect(notice).toBeVisible();
  await notice.getByRole("button", { name: "Dismiss", exact: true }).click();
  await page
    .getByRole("button", { name: "Morning brief", exact: true })
    .click();
  await page.getByText("Run history", { exact: true }).click();
  await expect(page.getByText("Some runs couldn’t be read.")).toBeVisible();
  await expect(page.getByText("Hasn’t run yet")).toBeHidden();
  await page
    .getByRole("button", { name: "Pause schedule", exact: true })
    .click();
  await expect(page.getByText("No upcoming runs")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("keeps the device selection open when it cannot be saved", async ({
  page,
}) => {
  await workspaceFixture(page, shellState, {
    layout: {},
    scheduling: {
      snapshot: { currentDevice: "local", devices, schedules },
      changeError: "native.scheduling.invalidSelection",
    },
  });
  await page.goto("/");
  const chooser = page.locator(".view-chooser");
  await chooser.getByRole("button", { name: "All views", exact: true }).click();
  await chooser.getByRole("button", { name: "Activity", exact: true }).click();
  await page.getByRole("button", { name: /Morning brief/ }).click();
  await page.getByRole("button", { name: "Devices", exact: true }).click();
  const form = page.getByRole("group", { name: "Devices" });
  await form.getByRole("checkbox", { name: "Notebook" }).check();
  await form.getByRole("button", { name: "Save" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Choose valid devices for this schedule.");
  await dialog.getByRole("button", { name: "Dismiss" }).click();
  await expect(form.getByRole("checkbox", { name: "Notebook" })).toBeChecked();
});
