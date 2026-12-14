import { expect, test, type Page } from "./test";
import { onboardingFixture } from "./onboarding-fixture";

test.use({ localizationMode: "real" });

async function prepare(page: Page) {
  await onboardingFixture(page, { startAtEntry: true, connected: false });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/");
  await page.getByRole("button", { name: /^Create a workspace/ }).click();
  await page
    .getByRole("textbox", { name: "Workspace name", exact: true })
    .fill("Field notes");
  await expect(page.locator(".setup-entry-enter-active")).toHaveCount(0);
}

async function controlFrames(page: Page) {
  await page.evaluate(() => {
    let id = 0;
    const frames = new Map<number, FrameRequestCallback>();
    window.requestAnimationFrame = (callback) => {
      frames.set(++id, callback);
      return id;
    };
    window.cancelAnimationFrame = (id) => {
      frames.delete(id);
    };
    Reflect.set(window, "creationTick", (time: number) => {
      for (const [id, callback] of [...frames]) {
        frames.delete(id);
        callback(time);
      }
    });
  });
}

async function tick(page: Page, time: number) {
  await page.evaluate(
    (time) => Reflect.get(window, "creationTick")(time),
    time,
  );
}

for (const ios of [false, true]) {
  test(`only shows Bend during forward steps on ${ios ? "iOS" : "a narrow desktop"}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 390, height: 794 });
    await onboardingFixture(page, {
      startAtEntry: true,
      flow: "firstDay",
      ios,
      connected: false,
    });
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/");
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    await page.getByRole("button", { name: /^Create a workspace/ }).click();
    await expect(page.locator("#workspace-name")).toBeVisible();
    await expect(page.locator(".setup-entry-enter-active")).toHaveCount(0);
    const art = page.locator(".frame-art");
    const panel = page.locator(".setup-panel");
    await expect(art).toHaveCount(0);
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await controlFrames(page);
    async function advance(label: string, from: number) {
      await button(label).press("Enter");
      await expect(panel).toHaveAttribute("data-transition-phase", "leaving");
      await tick(page, 0);
      await tick(page, 250);
      await expect(panel).toBeHidden();
      await tick(page, 900);
      const completed = page.locator(".setup-steps li").nth(from);
      await expect(completed.locator(".check")).toBeVisible();
      await expect(completed.locator(".sparkles")).toBeVisible();
      await expect(art).toHaveCSS("opacity", "1");
      await expect(art).toBeInViewport({ ratio: 1 });
      const stage = (await page.locator(".frame-stage").boundingBox())!;
      expect(await art.boundingBox()).toEqual(stage);
      const actor = art.locator(".bend-companion");
      await expect(actor).toBeInViewport({ ratio: 1 });
      expect((await actor.boundingBox())!.width).toBeGreaterThan(90);
      const capture = async (moment: string) => {
        const path = info.outputPath(`${label}-${moment}.png`);
        await page.screenshot({ path });
        await info.attach(moment, { path, contentType: "image/png" });
      };
      await capture("completion");
      const illustration = art.locator(".setup-illustration");
      const origin = await illustration.getAttribute("data-position");
      await tick(page, 1700);
      await capture("travel");
      await expect(illustration).not.toHaveAttribute("data-position", origin!);
      await expect(panel).toBeHidden();
      await tick(page, 2350);
      await expect(art).toHaveCSS("opacity", "0");
      await tick(page, 2700);
      await expect(art).toHaveCount(0);
      await expect(panel).not.toHaveAttribute("inert");
      await expect(
        page.locator(".setup-steps li").nth(from + 1),
      ).toHaveAttribute("aria-current", "step");
    }
    await advance("Create workspace", 0);
    await button("Back").press("Enter");
    await expect(page.locator("#workspace-name")).toBeVisible();
    await expect(art).toHaveCount(0);
    await advance("Continue", 0);
    await button("OpenAI").press("Enter");
    await button("API key").press("Enter");
    await page
      .getByLabel("API key or token", { exact: true })
      .fill("fixture-key");
    await button("Save AI access").press("Enter");
    await expect(art).toHaveCount(0);
    await advance("Check and continue", 1);
    await button("Continue").press("Enter");
    await expect(page.locator(".example-request")).toContainText("two tasks");
    await expect(art).toHaveCount(0);
    await advance("Skip", 2);
    await expect(page.locator(".about textarea")).toBeVisible();
  });
}

async function expectCreatedOnce(page: Page) {
  expect(
    await page.evaluate(
      () =>
        Reflect.get(window, "__ipcCalls").filter(
          (call: { args: { action?: string } }) =>
            call.args.action === "create",
        ).length,
    ),
  ).toBe(1);
  expect(
    await page.evaluate(() =>
      Reflect.get(window, "__onboardingFixture").progress(),
    ),
  ).toMatchObject({ step: "access", entered: false });
}

for (const stalled of [false, true]) {
  test(`creation retains the outgoing form until transparent and reveals the provider only after travel${stalled ? " with delayed frames" : ""}`, async ({
    page,
  }) => {
    await prepare(page);
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await controlFrames(page);
    await page.evaluate(() => {
      const observations: { phase: string | null; opacity: number }[] = [];
      Reflect.set(window, "creationObservations", observations);
      new MutationObserver(() => {
        const panel = document.querySelector<HTMLElement>(".setup-panel");
        if (panel?.querySelector("[id^=ai-heading--]")) {
          observations.push({
            phase: panel.getAttribute("data-transition-phase"),
            opacity: Number(getComputedStyle(panel).opacity),
          });
        }
      }).observe(document.body, {
        subtree: true,
        childList: true,
        attributes: true,
      });
    });
    const submit = page.getByRole("button", {
      name: "Create workspace",
      exact: true,
    });
    await submit.focus();
    await submit.press("Enter");
    const panel = page.locator(".setup-panel");
    const provider = page.getByRole("heading", {
      name: "Choose a provider",
      exact: true,
      includeHidden: true,
    });
    await expect(panel).toHaveAttribute("data-transition-phase", "leaving");
    await expect(provider).toHaveCount(0);
    await expect(panel).toHaveAttribute("inert", "");
    await tick(page, 0);
    await tick(page, 125);
    await expect(
      page.getByRole("textbox", {
        name: "Workspace name",
        exact: true,
        includeHidden: true,
      }),
    ).toHaveValue("Field notes");
    const opacity = await panel.evaluate((el) =>
      Number(getComputedStyle(el).opacity),
    );
    expect(opacity).toBeGreaterThan(0);
    expect(opacity).toBeLessThan(1);
    await expect(provider).toHaveCount(0);
    const exitTime = stalled ? 9000 : 250;
    await tick(page, exitTime);
    await expect(panel).toHaveCSS("opacity", "0");
    await expect(page.locator(".conversation-setup")).toHaveCount(1);
    await expect(provider).toHaveCount(0);
    await tick(page, exitTime + 1500);
    await expect(panel).toHaveAttribute("data-transition-phase", "travel");
    await expect(provider).toHaveCount(0);
    const handoffTime = stalled ? 20000 : 2350;
    await tick(page, handoffTime);
    await expect(provider).toHaveCount(1);
    await expect(panel).toHaveCSS("opacity", "0");
    await tick(page, handoffTime + 150);
    await expect(provider).toBeVisible();
    await expect(panel).toHaveAttribute("inert", "");
    await tick(page, handoffTime + 350);
    await expect(panel).not.toHaveAttribute("inert");
    await expect(provider).toBeFocused();
    const observations = (await page.evaluate(() =>
      Reflect.get(window, "creationObservations"),
    )) as { phase: string; opacity: number }[];
    expect(observations.length).toBeGreaterThan(0);
    expect(
      observations.every(
        ({ phase, opacity }) =>
          opacity === 0 || phase === "entering" || phase === "idle",
      ),
    ).toBe(true);
    await expectCreatedOnce(page);
  });
}

test("a rejected creation keeps the form usable without starting the handoff", async ({
  page,
}) => {
  await prepare(page);
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.evaluate(() => {
    const host = Reflect.get(window, "__TAURI_INTERNALS__");
    const original = host.invoke.bind(host);
    let rejected = false;
    host.invoke = (command: string, args: Record<string, unknown>) => {
      if (args?.action === "create" && !rejected) {
        rejected = true;
        return Promise.reject("native.workspace.create.none");
      }
      return original(command, args);
    };
  });
  const submit = page.getByRole("button", {
    name: "Create workspace",
    exact: true,
  });
  await submit.click();
  const error = page.getByRole("dialog", {
    name: "Action could not be completed",
  });
  await expect(error.getByRole("alert")).toHaveText("No folder was created.");
  await error.getByRole("button", { name: "Dismiss" }).click();
  await expect(error).toHaveCount(0);
  await expect(
    page.getByRole("textbox", { name: "Workspace name", exact: true }),
  ).toHaveValue("Field notes");
  await expect(page.locator(".setup-panel")).toHaveAttribute(
    "data-transition-phase",
    "idle",
  );
  await expect(page.locator(".setup-panel")).not.toHaveAttribute("inert");
  await expect(submit).toBeEnabled();
  await expect(page.locator(".ai-provider-grid")).toHaveCount(0);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await submit.click();
  await expect(
    page.getByRole("heading", { name: "Choose a provider", exact: true }),
  ).toBeVisible();
  await expectCreatedOnce(page);
});

for (const live of [false, true]) {
  test(`creation completes with ${live ? "live" : "initial"} reduced motion without replaying creation`, async ({
    page,
  }) => {
    await prepare(page);
    if (live) {
      await page.emulateMedia({ reducedMotion: "no-preference" });
      // Keep the preference change inside the leaving phase on busy browsers.
      await controlFrames(page);
    }
    const submit = page.getByRole("button", {
      name: "Create workspace",
      exact: true,
    });
    await submit.focus();
    await submit.press("Enter");
    if (live) {
      await expect(page.locator(".setup-panel")).toHaveAttribute(
        "data-transition-phase",
        "leaving",
      );
      await page.emulateMedia({ reducedMotion: "reduce" });
    }
    const provider = page.getByRole("heading", {
      name: "Choose a provider",
      exact: true,
    });
    await expect(provider).toBeVisible();
    await expect(page.locator(".setup-panel")).not.toHaveAttribute("inert");
    await expect(provider).toBeFocused();
    await expectCreatedOnce(page);
  });
}
