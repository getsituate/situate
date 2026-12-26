import { chooseSelect } from "./select";
import { test, expect, keyLabel } from "./test";
import { workspaceFixture, shellState } from "./workspace-fixture";
import { filesFixture } from "./files-fixture";

test("language and each format save independently while the chat draft remains intact", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await filesFixture(page);
  await page.goto("/");
  await page
    .getByRole("textbox", { name: keyLabel("navigation.message"), exact: true })
    .fill("An unsent question");
  await page
    .getByRole("button", { name: keyLabel("navigation.settings"), exact: true })
    .click();
  await chooseSelect(
    page.getByLabel(keyLabel("settings.language.label"), { exact: true }),
    "de",
  );
  await expect(page.locator("html")).toHaveAttribute("lang", "de");
  await expect(page.locator("[id^=settings-time-]")).toHaveAttribute(
    "data-value",
    "12",
  );
  await expect(page.locator("[id^=settings-date-]")).toHaveAttribute(
    "data-value",
    "mdy",
  );
  await expect(page.locator("[id^=settings-number-]")).toHaveAttribute(
    "data-value",
    "dot-comma",
  );
  await chooseSelect(page.locator("[id^=settings-time-]"), "24");
  await chooseSelect(page.locator("[id^=settings-date-]"), "ymd");
  await chooseSelect(page.locator("[id^=settings-number-]"), "dot-apostrophe");
  await expect(page.locator("[id^=settings-date-]")).toHaveAttribute(
    "data-value",
    "ymd",
  );
  await expect(page.locator("[id^=settings-time-]")).toHaveAttribute(
    "data-value",
    "24",
  );
  await expect(page.locator("[id^=settings-number-]")).toHaveAttribute(
    "data-value",
    "dot-apostrophe",
  );
  await expect(
    page.locator('[aria-labelledby^="formats-heading-"] p, .format-preview'),
  ).toHaveCount(0);
  await page
    .getByRole("button", { name: keyLabel("navigation.files"), exact: true })
    .click();
  const back = page.getByRole("button", {
    name: keyLabel("layoutUi.back"),
    exact: true,
  });
  await back.click();
  await expect(page.locator(".settings-view")).toBeVisible();
  await back.click();
  await expect(
    page.getByRole("textbox", {
      name: keyLabel("navigation.message"),
      exact: true,
    }),
  ).toHaveValue("An unsent question");
  await page
    .getByRole("button", { name: keyLabel("navigation.settings"), exact: true })
    .click();
  await expect(page.locator("[id^=settings-language-]")).toHaveAttribute(
    "data-value",
    "de",
  );
  await expect(page.locator("[id^=settings-time-]")).toHaveAttribute(
    "data-value",
    "24",
  );
  await expect(page.locator("[id^=settings-date-]")).toHaveAttribute(
    "data-value",
    "ymd",
  );
  await expect(page.locator("[id^=settings-number-]")).toHaveAttribute(
    "data-value",
    "dot-apostrophe",
  );
});

test("pane history restores the settings overview and the selected category on a phone", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  const button = (key: Parameters<typeof keyLabel>[0]) =>
    page.getByRole("button", { name: keyLabel(key), exact: true });
  const draft = page.getByRole("textbox", {
    name: keyLabel("navigation.message"),
    exact: true,
  });
  await draft.fill("Unsaved question");
  await button("navigation.openNavigation").click();
  await button("navigation.settings").click();
  const overview = page.getByRole("navigation", {
    name: keyLabel("settings.categories"),
    exact: true,
  });
  const appearance = overview.getByRole("button", {
    name: keyLabel("settings.appearance.title"),
    exact: true,
  });
  await appearance.click();
  const detail = page.getByRole("heading", {
    name: keyLabel("settings.appearance.title"),
    exact: true,
  });
  await expect(detail).toBeVisible();
  await expect(overview).toBeHidden();

  const back = button("layoutUi.back");
  const forward = button("layoutUi.forward");
  await back.click();
  await expect(overview).toBeVisible();
  await expect(detail).toBeHidden();
  await forward.click();
  await expect(detail).toBeVisible();

  await button("settings.back").click();
  await expect(appearance).toBeFocused();
  await expect(forward).toBeEnabled();
  await back.click();
  await expect(draft).toHaveValue("Unsaved question");
});

test("read-only settings stay visible without issuing writes", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState, {
    localization: {
      language: "en",
      formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
      writable: false,
    },
  });
  await page.goto("/");
  await page
    .getByRole("button", { name: keyLabel("navigation.settings"), exact: true })
    .click();
  await expect(
    page.getByText(keyLabel("localization.readOnly"), { exact: true }),
  ).toBeVisible();
  for (const field of ["language", "time", "date", "number"])
    await expect(page.locator(`[id^=settings-${field}-]`)).toBeDisabled();
  expect(
    await page.evaluate(() =>
      (Reflect.get(window, "__ipcCalls") as { command: string }[]).filter(
        (call) => call.command === "localization_update",
      ),
    ),
  ).toEqual([]);
});

test.describe("Sound settings", () => {
  test.use({ localizationMode: "real" });

  test(
    "previews each sound and retains individual choices when muted",
    { tag: ["@visual-desktop", "@visual-mobile"] },
    async ({ page, visual }) => {
      await workspaceFixture(page, shellState);
      await page.addInitScript(() => {
        const start = AudioBufferSourceNode.prototype.start;
        AudioBufferSourceNode.prototype.start = function (...args) {
          start.apply(this, args);
          if (this.buffer)
            document.documentElement.dataset.lastCue = String(
              this.buffer.duration,
            );
        };
      });
      await page.goto("/");
      const button = (name: string) =>
        page.getByRole("button", { name, exact: true });
      const settings = button("Settings");
      const navigation = button("Open navigation");
      await expect(settings.or(navigation).first()).toBeVisible();
      if (!(await settings.isVisible())) await navigation.click();
      await settings.click();
      await button("Sounds").click();
      const master = page.getByRole("switch", { name: "Sound effects" });
      const reply = page.getByRole("switch", { name: "Reply ready" });
      const background = page.getByRole("switch", {
        name: "Only for chats in the background",
      });
      await expect(master).toBeChecked();
      await expect(reply).toBeChecked();
      await expect(background).not.toBeChecked();
      await visual.capture("settings.sounds");
      const previews = page.getByRole("button", { name: /^Play sound:/ });
      await expect(previews).toHaveCount(7);
      for (const preview of await previews.all()) {
        await page.evaluate(() => {
          delete document.documentElement.dataset.lastCue;
        });
        await preview.click();
        await expect(page.locator("html")).toHaveAttribute(
          "data-last-cue",
          /^0\.[1-9]/,
        );
      }
      await reply.click();
      await background.click();
      await master.click();
      await expect(previews.first()).toBeDisabled();
      await expect(reply).toBeDisabled();
      await master.click();
      await expect(reply).not.toBeChecked();
      await expect(background).toBeChecked();
      await page.reload();
      await expect(settings.or(navigation).first()).toBeVisible();
      if (!(await reply.isVisible())) {
        if (!(await settings.isVisible())) await navigation.click();
        await settings.click();
        await button("Sounds").click();
      }
      await expect(reply).not.toBeChecked();
      await expect(background).toBeChecked();
    },
  );
});

test.describe("Privacy and troubleshooting settings", () => {
  test.use({ localizationMode: "real" });

  test(
    "can turn off usage analytics",
    { tag: ["@visual-desktop", "@visual-mobile"] },
    async ({ page, visual }) => {
      await workspaceFixture(page, shellState, { analyticsEnabled: true });
      await page.goto("/");
      const settings = page.getByRole("button", {
        name: "Settings",
        exact: true,
      });
      const navigation = page.getByRole("button", {
        name: "Open navigation",
        exact: true,
      });
      await expect(settings.or(navigation).first()).toBeVisible();
      if (!(await settings.isVisible())) await navigation.click();
      await settings.click();
      await page.getByRole("button", { name: "Privacy", exact: true }).click();
      await expect(
        page.getByRole("heading", { name: "Privacy", exact: true }),
      ).toBeVisible();
      await expect(
        page.getByRole("heading", { name: "Usage analytics", exact: true }),
      ).toBeVisible();
      const sharing = page.getByRole("switch", {
        name: "Share usage analytics with Situate",
      });
      await expect(sharing).toBeChecked();
      await visual.capture("settings.analytics-enabled");
      await sharing.click();
      await expect(sharing).not.toBeChecked();
      await expect(sharing).toBeEnabled();
      await visual.capture("settings.analytics-disabled");
    },
  );

  test(
    "can record failed model responses from Diagnostics",
    { tag: "@visual-desktop" },
    async ({ page, visual }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      await workspaceFixture(page, shellState, {
        analyticsEnabled: true,
        aiConnections: [],
      });
      await page.goto("/");
      await page.getByRole("button", { name: "Settings", exact: true }).click();
      await expect(
        page.getByRole("button", { name: "Model diagnostics", exact: true }),
      ).toHaveCount(0);
      await page
        .getByRole("button", { name: "AI & models", exact: true })
        .click();
      await expect(
        page.getByRole("heading", { name: "AI & models", exact: true }),
      ).toBeVisible();
      await expect(
        page.getByRole("switch", { name: "Record failed model responses" }),
      ).toHaveCount(0);
      await page
        .getByRole("button", { name: "Diagnostics", exact: true })
        .click();
      const troubleshooting = page.getByRole("region", {
        name: "Troubleshooting",
      });
      const recording = troubleshooting.getByRole("switch", {
        name: "Record failed model responses",
      });
      await expect(recording).toBeEnabled();
      await expect(recording).not.toBeChecked();
      await expect(recording).toHaveAccessibleDescription("On this device");
      await visual.capture("diagnostics.model-recording");

      await recording.focus();
      await recording.press("Space");
      const confirmation = page.getByRole("dialog", {
        name: "Enable recording?",
      });
      await expect(confirmation).toContainText(
        "Bug reports include recognized provider error codes even when recording is off. They never include the log file.",
      );
      await expect(recording).not.toBeChecked();
      await visual.capture("diagnostics.model-recording-confirmation");
      await confirmation.getByRole("button", { name: "Cancel" }).click();
      await expect(confirmation).not.toBeVisible();
      await expect(recording).not.toBeChecked();
      await expect(recording).toBeFocused();

      await recording.click();
      await confirmation
        .getByRole("button", { name: "Enable recording" })
        .click();
      await expect(confirmation).not.toBeVisible();
      await expect(recording).toBeChecked();
      await recording.click();
      await expect(recording).not.toBeChecked();
      await expect(confirmation).not.toBeVisible();
    },
  );
});

test("Google stays off until the test notice is accepted and can be paused", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState);
  await page.goto("/");
  const openExperiment = async () => {
    await page
      .getByRole("button", {
        name: keyLabel("navigation.settings"),
        exact: true,
      })
      .click();
    await page
      .getByRole("button", { name: keyLabel("settings.experimental.title") })
      .click();
  };
  await openExperiment();
  const toggle = page.getByRole("switch", {
    name: keyLabel("settings.experimental.google"),
  });
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await page
    .getByRole("dialog")
    .getByRole("button", { name: keyLabel("settings.experimental.cancel") })
    .click();
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await page
    .getByRole("dialog")
    .getByRole("button", {
      name: keyLabel("settings.experimental.enableGoogle"),
    })
    .click();
  await expect(toggle).toBeChecked();
  await expect(
    page.getByRole("heading", {
      name: keyLabel("settings.experimental.title"),
    }),
  ).toBeVisible();
  await expect(page.locator(".settings-content a")).toHaveCount(0);
  await page.reload();
  await openExperiment();
  await expect(toggle).toBeChecked();
  await toggle.click();
  await expect(toggle).not.toBeChecked();
});

test.describe("German settings layout", () => {
  test.use({ localizationMode: "real", locale: "de-DE" });
  for (const width of [320, 375, 768, 1440]) {
    test(
      `settings remain usable at ${width}px`,
      {
        tag:
          width === 320
            ? "@visual-mobile"
            : width === 1440
              ? "@visual-desktop"
              : [],
      },
      async ({ page, visual }) => {
        await page.setViewportSize({ width, height: 900 });
        await workspaceFixture(page, shellState, {
          localization: {
            language: "de",
            formats: { time: "24", date: "dmy-dot", number: "comma-dot" },
            writable: true,
          },
        });
        await page.goto("/");
        const settings = page.getByRole("button", {
          name: "Einstellungen",
          exact: true,
        });
        const navigation = page.getByRole("button", {
          name: "Navigation öffnen",
          exact: true,
        });
        await expect
          .poll(
            async () =>
              (await settings.isVisible()) || (await navigation.isVisible()),
          )
          .toBe(true);
        if (!(await settings.isVisible())) await navigation.click();
        await settings.click();
        if (width < 600) {
          await expect(
            page.getByRole("heading", { name: "Einstellungen", exact: true }),
          ).toBeVisible();
          await expect(
            page
              .getByRole("button", { name: "KI & Modelle", exact: true })
              .locator(".category-arrow"),
          ).toBeVisible();
          await visual.capture("settings.categories");
        }
        await page
          .getByRole("button", { name: "Sprache & Formate", exact: true })
          .click();
        await expect(
          page.getByRole("heading", { name: "Sprache & Formate", exact: true }),
        ).toBeVisible();
        await expect(
          page.getByLabel("Sprache der Oberfläche", { exact: true }),
        ).toHaveAttribute("data-value", "de");
        await chooseSelect(
          page.getByLabel("Zahlenformat", { exact: true }),
          "dot-apostrophe",
        );
        await expect(
          page.locator("[id^=settings-number-] + select option:checked"),
        ).toHaveText("1’234.56");
        expect(
          await page
            .locator(".settings-content")
            .evaluate((element) => element.scrollWidth <= element.clientWidth),
        ).toBe(true);
        expect(
          await page.evaluate(
            () => document.documentElement.scrollWidth <= innerWidth,
          ),
        ).toBe(true);
        await expect(page.locator("html")).toHaveAttribute("lang", "de");
        await visual.capture("settings.language-formats");
        await page
          .getByLabel("Sprache der Oberfläche", { exact: true })
          .click();
        await expect(page.getByRole("listbox")).toBeFocused();
        await expect(
          page.getByRole("option", { name: "Deutsch", exact: true }),
        ).toHaveAttribute("aria-selected", "true");
        if (width < 480) {
          const sheet = page.locator(".situate-select-popup.select-sheet");
          await expect(sheet).toBeVisible();
          const box = await sheet.boundingBox();
          expect(box!.x).toBe(0);
          expect(box!.y + box!.height).toBeLessThanOrEqual(900);
        }
        await visual.capture("settings.language-choices");
        await page.keyboard.press("Escape");
        await expect(
          page.getByLabel("Sprache der Oberfläche", { exact: true }),
        ).toBeFocused();
        await page
          .getByLabel("Sprache der Oberfläche", { exact: true })
          .press("ArrowDown");
        await expect(page.getByRole("listbox")).toBeFocused();
        await page.keyboard.press("Home");
        await page.keyboard.press("Enter");
        await expect(
          page.getByLabel("Interface language", { exact: true }),
        ).toHaveAttribute("data-value", "en");
        await expect(
          page.getByLabel("Number format", { exact: true }),
        ).toHaveAttribute("data-value", "dot-apostrophe");
        await chooseSelect(
          page.getByLabel("Interface language", { exact: true }),
          "de",
        );
        await expect(page.locator("html")).toHaveAttribute("lang", "de");
        if (width <= 760) await page.locator(".settings-back").click();
        await page
          .getByRole("button", { name: "Experimentelle Funktionen" })
          .click();
        await expect(
          page.getByRole("switch", { name: "Google" }),
        ).not.toBeChecked();
        await visual.capture("settings.experimental-off");
        await page.getByRole("switch", { name: "Google" }).click();
        await expect(
          page.getByRole("dialog", { name: "Google aktivieren?" }),
        ).toBeVisible();
        await visual.capture("settings.experimental-notice");
        await page
          .getByRole("dialog")
          .getByRole("button", { name: "Abbrechen" })
          .click();
      },
    );
  }
});
