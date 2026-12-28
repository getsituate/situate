import { expect, test } from "./test";
import { shellState, workspaceFixture } from "./workspace-fixture";
test.use({ localizationMode: "real", locale: "en-US" });

test("logs a browser layout warning without interrupting work and identifies an actual script error", async ({
  page,
}) => {
  await workspaceFixture(page, shellState);
  await page.route("**/src/main.ts", async (route) => {
    const response = await route.fetch();
    const source = await response.text();
    await route.fulfill({
      response,
      body: `${source}
const fixtureInvoke = window.__TAURI_INTERNALS__.invoke;
window.__TAURI_INTERNALS__.invoke = (command, args) =>
  command === "diagnostics_register"
    ? Promise.resolve({ producer_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa" })
    : fixtureInvoke(command, args);
window.addEventListener("fixture-script-error", () => {
  throw new TypeError("PRIVATE_EXCEPTION_MARKER /private/path token=private");
});`,
    });
  });
  await page.goto("/");
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await composer.fill("Unsent draft");
  const failures = () =>
    page.evaluate(() =>
      Reflect.get(window, "__ipcCalls")
        .filter(
          ({ command }: { command: string }) => command === "diagnostics_emit",
        )
        .flatMap(
          ({ args }: { args: Uint8Array }) =>
            JSON.parse(new TextDecoder().decode(args)).events,
        )
        .filter(({ event }: { event: string }) => event === "runtime.failed"),
    );
  await page.evaluate(() => {
    const box = document.body.appendChild(document.createElement("div"));
    const observer = new ResizeObserver(() => {
      box.style.height = "100px";
    });
    observer.observe(box);
    window.addEventListener(
      "error",
      () => {
        observer.disconnect();
        box.remove();
      },
      { once: true },
    );
  });
  await expect.poll(failures).toHaveLength(1);
  const dialog = page.getByRole("dialog", {
    name: "Oops. Something went wrong.",
  });
  await expect(dialog).toHaveCount(0);
  expect(await failures()).toMatchObject([
    {
      level: "warn",
      attributes: {
        boundary: "script",
        error_code: "resize_observer_deferred",
      },
    },
  ]);
  await expect(composer).toHaveValue("Unsent draft");

  await page.evaluate(() =>
    window.dispatchEvent(new Event("fixture-script-error")),
  );
  await expect(dialog).toBeVisible();
  await expect.poll(failures).toHaveLength(2);
  const [, failure] = await failures();
  expect(failure).toMatchObject({
    level: "error",
    attributes: {
      boundary: "script",
      error_type: "type_error",
      script_line: expect.any(Number),
      script_column: expect.any(Number),
    },
  });
  expect(JSON.stringify(failure)).not.toMatch(
    /PRIVATE_EXCEPTION_MARKER|\/private\/path|token=private|main\.ts/,
  );

  const maskedScript = "https://example.invalid/fixture.js";
  await page.route(maskedScript, (route) =>
    route.fulfill({
      contentType: "application/javascript",
      body: 'throw new Error("CROSS_ORIGIN_SENTINEL");',
    }),
  );
  await page.addScriptTag({ url: maskedScript });
  await expect.poll(failures).toHaveLength(3);
  const [, , masked] = await failures();
  expect(masked.level).toBe("error");
  expect(masked.attributes).toEqual({
    boundary: "script",
    error_code: "script_details_unavailable",
  });
});

for (const width of [1440, 390]) {
  test(
    `unexpected failure preserves work and offers a private report at ${width}px`,
    { tag: width < 600 ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual }) => {
      await page.setViewportSize({ width, height: 900 });
      await workspaceFixture(
        page,
        { ...shellState, mobile: width < 600 },
        {
          updates: { installedVersion: "0.1.6" },
        },
      );
      await page.goto("/");
      const composer = page.getByRole("textbox", {
        name: "Message",
        exact: true,
      });
      await composer.fill("PRIVATE_DRAFT_MARKER");
      await page.evaluate(() => {
        Object.defineProperty(crypto, "randomUUID", {
          configurable: true,
          value: () => "11111111-1111-4111-8111-111111111111",
        });
        void Promise.reject(
          new Error("PRIVATE_EXCEPTION_MARKER /private/path token=private"),
        );
      });
      const dialog = page.getByRole("dialog", {
        name: "Oops. Something went wrong.",
      });
      await expect(dialog).toBeVisible();
      await expect(
        dialog.getByRole("button", { name: "Reload workspace", exact: true }),
      ).toBeDisabled();
      await expect
        .poll(() =>
          dialog
            .locator(".recovery-bend")
            .evaluate(
              (el) =>
                el
                  .getAnimations({ subtree: true })
                  .filter((a) => a.playState === "running").length,
            ),
        )
        .toBe(0);
      await visual.capture("recovery.unexpected");
      await dialog
        .getByRole("button", { name: "Report a problem", exact: true })
        .click();
      const report = page.getByRole("dialog", {
        name: "Review problem report",
      });
      const description = report.getByLabel("What went wrong? (optional)");
      await expect(description).toBeFocused();
      await description.fill("Opening a view");
      await report.getByText("Technical details", { exact: true }).click();
      await expect(report).toContainText("Boundary: promise");
      const details = report.getByRole("textbox", {
        name: "Technical details",
      });
      await expect(details).toHaveValue(/app\.started/);
      await expect(details).not.toBeEditable();
      await expect(report).not.toContainText("PRIVATE_DRAFT_MARKER");
      await expect(report).not.toContainText("PRIVATE_EXCEPTION_MARKER");
      await expect(report).not.toContainText("/private/path");
      await visual.capture("recovery.report");
      await report.getByRole("button", { name: "Send report" }).click();
      const confirmation = page.getByRole("dialog", {
        name: "Report received",
      });
      await expect(confirmation).toBeVisible();
      const submissions = await page.evaluate(() =>
        Reflect.get(window, "__ipcCalls").filter(
          ({ command }: { command: string }) =>
            command === "diagnostic_report_send" ||
            command === "recovery_open_email",
        ),
      );
      expect(submissions).toMatchObject([
        {
          command: "diagnostic_report_send",
          args: {
            token: "fixture-preview",
            description: expect.stringContaining(
              "Opening a view\n\nBoundary: promise",
            ),
          },
        },
      ]);
      expect(JSON.stringify(submissions)).not.toMatch(
        /PRIVATE_|\/private\/path/,
      );
      await visual.capture("recovery.received");
      await confirmation.getByRole("button", { name: "Close" }).click();
      await expect(composer).toHaveValue("PRIVATE_DRAFT_MARKER");
      await expect(
        page.getByRole("button", { name: "Review error", exact: true }),
      ).toHaveCount(0);
      await page.evaluate(() => {
        void Promise.reject(new Error("PRIVATE_EXCEPTION_MARKER"));
      });
      await expect(page.getByRole("dialog")).not.toBeVisible();
      await expect(
        page.getByRole("button", { name: "Review error", exact: true }),
      ).toHaveCount(0);
    },
  );
}
