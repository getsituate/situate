import { expect, test, type Page } from "./test";
import { onboardingFixture } from "./onboarding-fixture";
import { newOnboardingRecord } from "../../src/onboarding/types";

const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const about = (page: Page) =>
  page.getByRole("textbox", { name: "A little about you and how you work" });
const step = (page: Page) => page.locator('.setup-steps [aria-current="step"]');

test.use({ localizationMode: "real" });

async function taskLayout(page: Page) {
  return page.locator(".setup-frame").evaluate((frame) => {
    function bounds(selector: string) {
      const { x, y, width, height } = frame
        .querySelector(selector)!
        .getBoundingClientRect();
      return [x, y, width, height].map(Math.round);
    }
    return {
      logo: bounds(".frame-identity img"),
      steps: bounds(".setup-steps .number"),
      card: bounds(".setup-panel"),
      content: bounds(".setup-task-scroll").slice(0, 3),
      actions: bounds(".setup-panel footer"),
    };
  });
}

test("editing a verified workspace keeps one folder and its AI check", async ({
  page,
}) => {
  await onboardingFixture(page, {
    flow: "firstDay",
    startAtEntry: true,
    connected: false,
  });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/");
  await page.getByRole("button", { name: /^Create a workspace/ }).click();
  const name = page.locator("#workspace-name");
  await name.fill("Studio");
  await page.locator('.appearance-option:has(input[value="sky"])').click();
  await button(page, "Create workspace").click();
  await button(page, "OpenAI").click();
  await button(page, "API key").click();
  await page
    .getByLabel("API key or token", { exact: true })
    .fill("fixture-key");
  await button(page, "Save AI access").click();
  await button(page, "Check and continue").click();
  await expect(step(page)).toContainText("How Situate works");
  const back = button(page, "Back");
  const next = button(page, "Continue");
  await back.click();
  await back.click();
  await expect(name).toHaveValue("Studio");
  await expect(page.locator('input[value="sky"]')).toBeChecked();
  await name.fill("Existing");
  await expect(page.locator("#folder-error")).toBeVisible();
  await expect(next).toBeDisabled();
  await name.fill("Field notes");
  await page.locator('.appearance-option:has(input[value="cobalt"])').click();
  await next.click();
  await expect(page.locator("html")).toHaveAttribute(
    "data-workspace-accent",
    "cobalt",
  );
  await expect(step(page)).toContainText("Connect AI");
  await back.click();
  await expect(name).toHaveValue("Field notes");
  await expect(page.locator("#workspace-parent")).toHaveValue(
    "/Documents/Field notes",
  );
  await expect(page.locator('input[value="cobalt"]')).toBeChecked();
  await next.click();
  await next.click();
  await expect(step(page)).toContainText("How Situate works");
  const calls = await page.evaluate(() =>
    (
      Reflect.get(window, "__onboardingFixture").calls as {
        command: string;
        args: { action?: string };
      }[]
    ).map(({ command, args }) =>
      command === "workspace_action" ? args.action : command,
    ),
  );
  expect(calls.filter((action) => action === "create")).toHaveLength(1);
  expect(
    calls.filter((action) => action === "workspace_setup_update"),
  ).toHaveLength(1);
  expect(calls.filter((action) => action === "ai_model_check")).toHaveLength(1);
});

test.describe("iOS Documents", () => {
  test.use({
    isMobile: true,
    hasTouch: true,
    viewport: { width: 320, height: 680 },
  });
  test("resumes guided setup when no flow is supplied", async ({ page }) => {
    await onboardingFixture(page, {
      ios: true,
      record: {
        ...newOnboardingRecord(),
        step: "method",
        sourceDescription: "Garden journals",
      },
    });
    await page.goto("/");
    await expect(
      page.getByRole("textbox", { name: "Where are your notes and tasks?" }),
    ).toHaveValue("Garden journals");
  });

  for (const reducedMotion of ["reduce", "no-preference"] as const) {
    const tag = reducedMotion === "reduce" ? " @visual-mobile" : "";
    test(`quiet creation and optional About you with motion: ${reducedMotion}${tag}`, async ({
      page,
      visual,
    }) => {
      await onboardingFixture(page, {
        ios: true,
        startAtEntry: true,
        flow: "firstDay",
      });
      await page.emulateMedia({ reducedMotion });
      await page.goto("/");
      await page.getByRole("button", { name: /^Create a workspace/ }).click();
      await expect(page.locator(".setup-steps li")).toHaveCount(4);
      await expect(page.locator(".frame-art")).toHaveCount(0);
      await page.locator("#workspace-name").fill("Garden notes");
      if (reducedMotion === "reduce")
        await visual.capture("onboarding.ios.creation");
      await button(page, "Create workspace").click();
      await button(page, "Back").click();
      await expect(page.locator("#workspace-name")).toHaveValue("Garden notes");
      await button(page, "Continue").click();
      await button(page, "OpenAI").click();
      await button(page, "API key").click();
      await page
        .getByLabel("API key or token", { exact: true })
        .fill("fixture-key");
      await button(page, "Save AI access").click();
      await button(page, "Check and continue").click();
      await expect(step(page)).toContainText("How Situate works");
      if (reducedMotion === "reduce")
        await visual.capture("onboarding.ios.context-example");
      await button(page, "Skip").click();
      await expect(about(page)).toHaveValue("");
      if (reducedMotion === "reduce") {
        await visual.capture("onboarding.ios.about-you");
        await about(page).fill("Garden journals");
        await setKeyboardHeight(page, 308);
        await expect(about(page)).toBeInViewport({ ratio: 1 });
        await expect(button(page, "Finish setup")).toBeInViewport({
          ratio: 1,
        });
        await setKeyboardHeight(page, null);
        await button(page, "Back").click();
        await button(page, "Continue").click();
        await expect(about(page)).toHaveValue("Garden journals");
      }
      await expect(page.locator(".frame-art")).toHaveCount(0);
      await button(page, "Finish setup").click();
      if (reducedMotion === "no-preference") {
        await expect(
          page.locator(".finale-frame .art-canvas"),
        ).toHaveJSProperty("clientWidth", 320);
        await expect(
          page.locator(".finale-frame .art-canvas"),
        ).toHaveJSProperty("clientHeight", 680);
        await page.getByRole("button", { name: /Go to workspace/ }).click();
      }
      await expect(page.locator(".setup-finale-overlay")).toHaveCount(0);
      await expect(
        page.getByRole("heading", { name: "First steps in Situate" }),
      ).toBeVisible();
      await expect(page.locator(".first-steps .intro img")).toHaveCount(0);
    });
  }
});

const setupCopy = {
  en: {
    create: "Create a workspace",
    createSubmit: "Create workspace",
    connect: "Connect AI",
    keyMethod: "API key",
    key: "API key or token",
    save: "Save AI access",
    check: "Check and continue",
    failure: "Action could not be completed",
    dismiss: "Dismiss",
    retry: "Try again",
    explain: "How Situate works",
    request: "Request",
    result: "Result",
    next: "Continue",
    change: "Change connection",
    examples: [
      ["Save an idea", "Six friends", "Pizza night on Saturday"],
      ["Create tasks", "two tasks", "Pick up drinks"],
      [
        "Use notes and tasks together",
        "What’s left",
        "gluten-free pizza dough",
      ],
      ["Find time to shop", "an hour", "calendar plugin with read access"],
      [
        "Ask Situate to build a plugin",
        "recipe collection",
        "Tomato and basil salad",
      ],
    ],
    about: "About you",
    aboutField: "A little about you and how you work",
    back: "Back",
    finish: "Finish setup",
    firstSteps: "First steps in Situate",
    message: "Message",
  },
  de: {
    create: "Arbeitsbereich erstellen",
    createSubmit: "Arbeitsbereich erstellen",
    connect: "KI verbinden",
    keyMethod: "API-Schlüssel",
    key: "API-Schlüssel oder Token",
    save: "KI-Zugang speichern",
    check: "Prüfen und weiter",
    failure: "Aktion konnte nicht ausgeführt werden",
    dismiss: "Schließen",
    retry: "Erneut versuchen",
    explain: "So funktioniert Situate",
    request: "Anfrage",
    result: "Ergebnis",
    next: "Weiter",
    change: "Verbindung ändern",
    examples: [
      ["Eine Idee festhalten", "sechs Freunde", "Pizzaabend am Samstag"],
      ["Aufgaben anlegen", "zwei Aufgaben", "Getränke besorgen"],
      [
        "Notizen und Aufgaben zusammen nutzen",
        "beim Einkauf",
        "glutenfreien Pizzateig",
      ],
      [
        "Zeit zum Einkaufen finden",
        "eine Stunde",
        "Kalender-Plugin mit Lesezugriff",
      ],
      [
        "Ein eigenes Plugin entwickeln lassen",
        "Rezeptsammlung",
        "Tomatensalat mit Basilikum",
      ],
    ],
    about: "Über dich",
    aboutField: "Ein paar Worte über dich und deine Arbeitsweise",
    back: "Zurück",
    finish: "Einrichtung abschließen",
    firstSteps: "Erste Schritte in Situate",
    message: "Nachricht",
  },
};
async function setKeyboardHeight(page: Page, height: number | null) {
  await page.evaluate((height) => {
    const viewport = window.visualViewport!;
    if (height === null) Reflect.deleteProperty(viewport, "height");
    else
      Object.defineProperty(viewport, "height", {
        value: height,
        configurable: true,
      });
    viewport.dispatchEvent(new Event("resize"));
  }, height);
}

for (const mobile of [false, true]) {
  const language = mobile ? "de" : "en";
  const copy = setupCopy[language];
  test.describe(mobile ? "narrow first day" : "desktop first day", () => {
    test.use({
      locale: mobile ? "de-DE" : "en-US",
      isMobile: mobile,
      hasTouch: mobile,
    });
    test(
      "verifies access before explaining Situate, retains About you, and opens an ordinary chat",
      { tag: mobile ? "@visual-mobile" : ["@visual-desktop", "@webkit-smoke"] },
      async ({ page, visual }) => {
        if (mobile) await page.setViewportSize({ width: 390, height: 751 });
        const aboutField = page.getByRole("textbox", {
          name: copy.aboutField,
          exact: true,
        });
        await onboardingFixture(page, {
          flow: "firstDay",
          startAtEntry: true,
          failFirstModelCheck: true,
          german: mobile,
        });
        await page.emulateMedia({ reducedMotion: "reduce" });
        await page.goto("/");
        await page
          .getByRole("button", { name: new RegExp(`^${copy.create}`) })
          .click();
        await expect(step(page)).toContainText(copy.create);
        await expect(page.locator(".setup-steps li")).toHaveCount(4);
        const name = page.locator("#workspace-name");
        const folder = page.locator("#workspace-parent");
        const layout = await taskLayout(page);
        if (mobile) {
          const [left, , width] = layout.logo;
          expect(left! + width! / 2).toBeCloseTo(
            page.viewportSize()!.width / 2,
            0,
          );
          await expect(page.locator(".frame-art")).toBeHidden();
        }
        const originalName = await name.inputValue();
        const originalFolder = await folder.inputValue();
        await button(page, copy.createSubmit).click();
        await expect(step(page)).toContainText(copy.connect);
        await expect(
          page.getByRole("button", {
            name: /^(Finish later|Später abschließen)$/,
          }),
        ).toHaveCount(0);
        await expect(button(page, copy.check)).toHaveCount(0);
        const back = button(page, copy.back);
        const next = button(page, copy.next);
        await back.click();
        await expect(step(page)).toContainText(copy.create);
        await expect(name).toHaveValue(originalName);
        await expect(folder).toHaveValue(originalFolder);
        await expect(page.locator('input[value="violet"]')).toBeChecked();
        await next.click();
        await expect(step(page)).toContainText(copy.connect);
        expect(await taskLayout(page)).toEqual(layout);
        await button(page, "OpenAI").click();
        await button(page, copy.keyMethod).click();
        const key = page.getByLabel(copy.key, { exact: true });
        const save = button(page, copy.save);
        await key.fill("fixture-key");

        if (mobile) {
          await page.setViewportSize({ width: 320, height: 568 });
          await setKeyboardHeight(page, 308);
          await expect(key).toBeFocused();
          await expect(key).toHaveValue("fixture-key");
          await expect(key).toBeInViewport({ ratio: 1 });
          await expect(save).toBeInViewport({ ratio: 1 });
          const keyBox = (await key.boundingBox())!;
          const saveBox = (await save.boundingBox())!;
          expect(keyBox.y + keyBox.height).toBeLessThan(saveBox.y);
          await setKeyboardHeight(page, null);
          await page.setViewportSize({ width: 390, height: 751 });
        }

        await save.click();
        const check = button(page, copy.check);
        await expect(check).toBeInViewport({ ratio: 1 });
        await button(page, copy.change).click();
        await expect(button(page, "OpenAI")).toBeVisible();
        await expect(page.locator(".ai-note")).toHaveCount(0);
        await button(page, "OpenAI").click();
        await expect(button(page, copy.keyMethod)).toBeVisible();
        await expect(page.locator(".ai-note")).toHaveCount(0);
        expect(await taskLayout(page)).toEqual(layout);
        await visual.capture("onboarding.first-day.change-connection");
        await back.click();
        await back.click();
        await expect(check).toBeEnabled();
        await expect(
          page.locator('.setup-access-panel [role="status"]'),
        ).toBeEmpty();
        await expect(check).toBeInViewport({ ratio: 1 });
        expect(await taskLayout(page)).toEqual(layout);
        await visual.capture("onboarding.first-day.model-ready");
        await check.click();
        const failure = page.getByRole("dialog", { name: copy.failure });
        await expect(failure).toBeVisible();
        await expect(step(page)).toContainText(copy.connect);
        await visual.capture("onboarding.first-day.model-check-failed");
        await failure
          .getByRole("button", { name: copy.dismiss, exact: true })
          .click();
        await button(page, copy.retry).click();
        await expect(step(page)).toContainText(copy.explain);
        const illustration = page.locator(".frame-art");
        if (mobile) await expect(illustration).toBeHidden();
        else await expect(illustration).toBeInViewport({ ratio: 1 });
        const story = page.locator(".example-story");
        const progress = page.locator(".example-progress");
        const dots = progress.locator("span");
        await expect(dots).toHaveCount(copy.examples.length);
        const thread = page.locator(".example-thread");
        const markers = page.locator(".setup-steps .number");
        const firstMarker = (await markers.first().boundingBox())!;
        const lastMarker = (await markers.last().boundingBox())!;
        expect(lastMarker.x - firstMarker.x).toBeGreaterThan(
          3 * firstMarker.width,
        );
        const firstNext = (await next.boundingBox())!;
        for (const [
          index,
          [title, request, result],
        ] of copy.examples.entries()) {
          if (index > 0) await next.click();
          await expect(
            page.getByRole("heading", { name: title, exact: true }),
          ).toBeFocused();
          await expect(step(page)).toContainText(copy.explain);
          await expect(story).toHaveText(
            language === "de"
              ? "Pizzaabend mit Freunden"
              : "Pizza night with friends",
          );
          await expect(
            page.getByRole("heading", { name: title, exact: true }),
          ).toHaveAccessibleDescription(
            language === "de"
              ? `Beispiel ${index + 1} von 5`
              : `Example ${index + 1} of 5`,
          );
          await expect(progress).toBeInViewport({ ratio: 1 });
          await expect(progress.locator(".current")).toHaveCount(1);
          await expect(dots.nth(index)).toHaveClass(/current/);
          expect(await taskLayout(page)).toEqual(layout);
          const box = (await progress.boundingBox())!;
          expect(box.y + box.height).toBeLessThan(
            (await next.boundingBox())!.y,
          );
          await expect(button(page, copy.request)).toHaveAttribute(
            "aria-pressed",
            "true",
          );
          await expect(thread).toContainText(request);
          await expect(next).toBeInViewport({ ratio: 1 });
          await expect
            .poll(async () => (await next.boundingBox())?.y)
            .toBeCloseTo(firstNext.y, 0);
          if (index === 0)
            await visual.capture("onboarding.first-day.note-request");
          await button(page, copy.result).click();
          await expect(thread).toContainText(result);
          if (index === 2) {
            const sources = thread.locator(".example-sources li");
            await expect(sources).toHaveCount(3);
            await visual.capture("onboarding.first-day.context-example");
            if (!mobile) {
              const viewport = page.viewportSize()!;
              await page.setViewportSize({ width: 1040, height: 700 });
              await expect(illustration).toBeInViewport({ ratio: 1 });
              await expect(next).toBeInViewport({ ratio: 1 });
              await visual.capture("onboarding.first-day.context-example");
              await sources.last().scrollIntoViewIfNeeded();
              await expect(sources.last()).toBeInViewport({ ratio: 1 });
              await expect(next).toBeInViewport({ ratio: 1 });
              await page.setViewportSize(viewport);
            }
          }
        }
        await visual.capture("onboarding.first-day.plugin-example");
        const reply = thread.locator("li").last();
        const showRecipe = () =>
          reply.evaluate((row) => row.scrollIntoView({ block: "center" }));
        await showRecipe();
        await expect(reply).toBeInViewport({ ratio: 1 });
        await expect(next).toBeInViewport({ ratio: 1 });
        if (mobile) {
          for (const viewport of [
            { width: 320, height: 568 },
            { width: 751, height: 390 },
          ]) {
            await page.setViewportSize(viewport);
            await expect(illustration).toBeHidden();
            await expect(next).toBeInViewport({ ratio: 1 });
            await showRecipe();
            await expect(progress).toBeInViewport({ ratio: 1 });
            await expect(reply).toBeInViewport({
              ratio: 1,
            });
            await expect(next).toBeInViewport({ ratio: 1 });
          }
          await page.setViewportSize({ width: 390, height: 751 });
        } else {
          await expect(illustration).toBeInViewport({ ratio: 1 });
        }
        await next.click();
        await expect(step(page)).toContainText(copy.about);
        await expect(
          page.getByRole("button", {
            name: /^(Skip for now|Jetzt überspringen)$/,
          }),
        ).toHaveCount(0);
        expect(await taskLayout(page)).toEqual(layout);
        await visual.capture("onboarding.first-day.about-you");
        const description = mobile
          ? "Ich sammle Notizen zu Stadtgärten."
          : "I research urban gardens and keep field notes.";
        await aboutField.fill(description);
        const finish = button(page, copy.finish);
        if (mobile) {
          await page.setViewportSize({ width: 320, height: 568 });
          await setKeyboardHeight(page, 308);
          await expect(aboutField).toBeFocused();
          await expect(aboutField).toBeInViewport({ ratio: 1 });
          await expect(finish).toBeInViewport({ ratio: 1 });
          const draftBox = (await aboutField.boundingBox())!;
          const finishBox = (await finish.boundingBox())!;
          expect(draftBox.y + draftBox.height).toBeLessThan(finishBox.y);
          await setKeyboardHeight(page, null);
          await page.setViewportSize({ width: 751, height: 390 });
          await expect(aboutField).toHaveValue(description);
          await expect(finish).toBeInViewport({ ratio: 1 });
          await page.setViewportSize({ width: 390, height: 751 });
        }
        for (const [title] of [...copy.examples].reverse()) {
          await back.click();
          await expect(
            page.getByRole("heading", { name: title, exact: true }),
          ).toBeFocused();
          await expect(button(page, copy.request)).toHaveAttribute(
            "aria-pressed",
            "true",
          );
        }
        await back.click();
        await expect(step(page)).toContainText(copy.connect);
        await back.click();
        await expect(step(page)).toContainText(copy.create);
        await next.click();
        await expect(step(page)).toContainText(copy.connect);
        await next.click();
        await expect(step(page)).toContainText(copy.explain);
        await button(page, language === "de" ? "Überspringen" : "Skip").click();
        await expect(aboutField).toHaveValue(description);
        await finish.click();
        await expect(
          page.getByRole("heading", { name: copy.firstSteps }),
        ).toBeVisible();
        await expect(
          page.getByRole("textbox", { name: copy.message }),
        ).toHaveValue("");
        await visual.capture("onboarding.first-day.new-chat");
        const commands = await page.evaluate(() =>
          (
            Reflect.get(window, "__onboardingFixture").calls as {
              command: string;
              args: Record<string, unknown>;
            }[]
          ).filter(
            ({ command }) =>
              command === "onboarding_action" ||
              command === "ai_model_check" ||
              command === "ai_conversation_action",
          ),
        );
        expect(
          commands.filter(({ command }) => command === "ai_model_check"),
        ).toHaveLength(2);
        expect(
          commands.some(
            ({ command, args }) =>
              command === "onboarding_action" ||
              (args.action as { type?: string } | undefined)?.type === "submit",
          ),
        ).toBe(false);
      },
    );
  });
}

test(
  "an empty About you can be completed without replaying the finale on reopen",
  { tag: "@webkit-smoke" },
  async ({ page }) => {
    await onboardingFixture(page, { flow: "firstDay" });
    await page.goto("/");
    await button(page, "Check and continue").click();
    await button(page, "Skip").click();
    await expect(about(page)).toHaveValue("");
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await page.evaluate(() => {
      const host = Reflect.get(window, "__TAURI_INTERNALS__");
      const invoke = host.invoke;
      let listStarted!: () => void;
      const loading = new Promise<void>((resolve) => {
        listStarted = resolve;
      });
      const pending = new Promise<void>((resolve) => {
        Reflect.set(window, "__releaseList", resolve);
      });
      host.invoke = async (command: string, args: unknown) => {
        if (command === "layout_load") await loading;
        if (command === "ai_conversations") {
          listStarted();
          await pending;
        }
        return invoke(command, args);
      };
    });
    await button(page, "Finish setup").click();
    await expect(
      page.getByRole("heading", { name: "Make yourself at home." }),
    ).toBeVisible();
    await expect(
      page
        .locator(".setup-finale-overlay")
        .getByRole("button", { name: /Go to workspace/ }),
    ).toBeFocused();
    await page
      .locator(".setup-finale-overlay")
      .getByRole("button", { name: /Go to workspace/ })
      .click();
    await expect(page.locator(".setup-finale-overlay")).toHaveCount(0);
    await expect(
      page.getByRole("heading", { name: "First steps in Situate" }),
    ).toBeVisible();
    await page.evaluate(() => Reflect.get(window, "__releaseList")());
    await page.reload();
    await expect(page.locator(".setup-finale-overlay")).toHaveCount(0);
    await expect(page.locator(".setup-frame")).toHaveCount(0);
    await page.getByLabel("New chat", { exact: true }).click();
    await expect(
      page.getByRole("heading", { name: "First steps in Situate" }),
    ).toBeVisible();
  },
);

test("an unfinished legacy workspace offers a fresh start and retains the old folder", async ({
  page,
}) => {
  await onboardingFixture(page, {
    flow: "legacy",
    record: {
      ...newOnboardingRecord(),
      step: "proposal",
      description: "Read the field notes",
    },
  });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/");
  await expect(
    page.getByRole("heading", { name: "This workspace’s setup is unfinished" }),
  ).toBeVisible();
  await expect(button(page, "Check and continue")).toHaveCount(0);
  await button(page, "Create a new workspace").click();
  const name = page.getByRole("textbox", {
    name: "Workspace name",
    exact: true,
  });
  await name.fill("Existing");
  await expect(button(page, "Create workspace")).toBeDisabled();
  await name.fill("Fresh field notes");
  await button(page, "Create workspace").click();
  await expect(step(page)).toContainText("Connect AI");
  const calls = await page.evaluate(
    () =>
      Reflect.get(window, "__onboardingFixture").calls as {
        command: string;
        args: Record<string, unknown>;
      }[],
  );
  expect(
    calls
      .filter(({ command }) => command === "workspace_action")
      .map(({ args }) => args.action),
  ).toEqual(["create"]);
  expect(
    calls.some(
      ({ command }) =>
        command === "onboarding_save" || command === "onboarding_action",
    ),
  ).toBe(false);
});
