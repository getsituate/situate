import { expect, test, type Page } from "./test";
import { onboardingFixture } from "./onboarding-fixture";
import { newOnboardingRecord } from "../../src/onboarding/types";

const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const about = (page: Page) =>
  page.getByRole("textbox", { name: "A little about you and how you work" });
const step = (page: Page) => page.locator('.setup-steps [aria-current="step"]');

test.use({ localizationMode: "real" });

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
      await button(page, "Continue").click();
      await button(page, "Continue").click();
      await expect(about(page)).toHaveValue("");
      if (reducedMotion === "reduce") {
        await visual.capture("onboarding.ios.about-you");
        await about(page).fill("Garden journals");
        await setKeyboardHeight(page, 308);
        await expect(about(page)).toBeInViewport({ ratio: 1 });
        await expect(button(page, "Open workspace")).toBeInViewport({
          ratio: 1,
        });
        await setKeyboardHeight(page, null);
        await button(page, "Back").click();
        await button(page, "Continue").click();
        await expect(about(page)).toHaveValue("Garden journals");
      }
      await expect(page.locator(".frame-art")).toHaveCount(0);
      await button(page, "Open workspace").click();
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
    overview: "Put what you know to work.",
    explain: "How Situate works",
    draft: /Hi Lea, the review is Thursday at 10:00/,
    sources: [
      /Project note · Review on Thursday/,
      /Task · Send the revised estimate/,
    ],
    request: "Request",
    requested: /Draft a reply to Lea/,
    next: "Continue",
    plugins: "Build tools for the way you work.",
    pluginReply: /Read-only access is enough/,
    about: "About you",
    aboutField: "A little about you and how you work",
    back: "Back",
    open: "Open workspace",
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
    overview: "Arbeite mit dem, was du schon weißt.",
    explain: "So funktioniert Situate",
    draft: /Hallo Lea, die Besprechung ist am Donnerstag um 10 Uhr/,
    sources: [
      /Projektnotiz · Besprechung: Donnerstag/,
      /Aufgabe · Kostenschätzung/,
    ],
    request: "Anfrage",
    requested: /Entwirf eine Antwort an Lea/,
    next: "Weiter",
    plugins: "Baue Werkzeuge, die zu deiner Arbeit passen.",
    pluginReply: /Dafür reicht Lesezugriff/,
    about: "Über dich",
    aboutField: "Ein paar Worte über dich und deine Arbeitsweise",
    back: "Zurück",
    open: "Arbeitsbereich öffnen",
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
        await button(page, copy.createSubmit).click();
        await expect(step(page)).toContainText(copy.connect);
        await expect(
          page.getByRole("button", {
            name: /^(Finish later|Später abschließen)$/,
          }),
        ).toHaveCount(0);
        await expect(button(page, copy.check)).toHaveCount(0);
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
        if (mobile) {
          const priceNotice = page.getByRole("status").filter({
            hasText: /Dein Anbieter kann die Anfrage berechnen/,
          });
          await expect(priceNotice).toBeInViewport({ ratio: 1 });
          const noticeBox = (await priceNotice.boundingBox())!;
          const checkBox = (await check.boundingBox())!;
          expect(noticeBox.y + noticeBox.height).toBeLessThan(checkBox.y);
          await visual.capture("onboarding.first-day.model-ready");
        }
        await check.click();
        const failure = page.getByRole("dialog", { name: copy.failure });
        await expect(failure).toBeVisible();
        await expect(step(page)).toContainText(copy.connect);
        await visual.capture("onboarding.first-day.model-check-failed");
        await failure
          .getByRole("button", { name: copy.dismiss, exact: true })
          .click();
        await button(page, copy.retry).click();
        await expect(
          page.getByRole("heading", { name: copy.overview }),
        ).toBeVisible();
        await expect(step(page)).toContainText(copy.explain);
        const next = button(page, copy.next);
        const illustration = page.locator(".frame-art");
        if (mobile) await expect(illustration).toBeHidden();
        else await expect(illustration).toBeInViewport({ ratio: 1 });
        await expect(next).toBeInViewport({ ratio: 1 });
        await expect(page.getByText(copy.draft)).toBeInViewport({ ratio: 1 });
        for (const source of copy.sources)
          await expect(page.getByText(source)).toBeVisible();
        await visual.capture("onboarding.first-day.context-example");
        if (!mobile) {
          const viewport = page.viewportSize()!;
          await page.setViewportSize({ width: 1040, height: 700 });
          await expect(illustration).toBeInViewport({ ratio: 1 });
          await expect(next).toBeInViewport({ ratio: 1 });
          await visual.capture("onboarding.first-day.context-example");
          const taskSource = page.getByText(copy.sources[1]);
          await taskSource.scrollIntoViewIfNeeded();
          await expect(taskSource).toBeInViewport({ ratio: 1 });
          await expect(next).toBeInViewport({ ratio: 1 });
          await page.setViewportSize(viewport);
        }
        await button(page, copy.request).click();
        await expect(button(page, copy.request)).toHaveAttribute(
          "aria-pressed",
          "true",
        );
        await expect(page.getByText(copy.requested)).toBeInViewport({
          ratio: 1,
        });
        await expect(page.getByText(copy.draft)).toHaveCount(0);
        await next.click();
        await expect(
          page.getByRole("heading", { name: copy.plugins }),
        ).toBeFocused();
        await expect(step(page)).toContainText(copy.explain);
        await expect(next).toBeInViewport({ ratio: 1 });
        await visual.capture("onboarding.first-day.plugin-example");
        const reply = page.getByText(copy.pluginReply);
        await reply.scrollIntoViewIfNeeded();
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
            await page.getByText(copy.pluginReply).scrollIntoViewIfNeeded();
            await expect(page.getByText(copy.pluginReply)).toBeInViewport({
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
        await visual.capture("onboarding.first-day.about-you");
        const description = mobile
          ? "Ich sammle Notizen zu Stadtgärten."
          : "I research urban gardens and keep field notes.";
        await aboutField.fill(description);
        const open = button(page, copy.open);
        if (mobile) {
          await page.setViewportSize({ width: 320, height: 568 });
          await setKeyboardHeight(page, 308);
          await expect(aboutField).toBeFocused();
          await expect(aboutField).toBeInViewport({ ratio: 1 });
          await expect(open).toBeInViewport({ ratio: 1 });
          const draftBox = (await aboutField.boundingBox())!;
          const openBox = (await open.boundingBox())!;
          expect(draftBox.y + draftBox.height).toBeLessThan(openBox.y);
          await setKeyboardHeight(page, null);
          await page.setViewportSize({ width: 751, height: 390 });
          await expect(aboutField).toHaveValue(description);
          await expect(open).toBeInViewport({ ratio: 1 });
          await page.setViewportSize({ width: 390, height: 751 });
        }
        await button(page, copy.back).click();
        await next.click();
        await expect(aboutField).toHaveValue(description);
        await open.click();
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
    await button(page, "Continue").click();
    await button(page, "Continue").click();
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
    await button(page, "Open workspace").click();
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
