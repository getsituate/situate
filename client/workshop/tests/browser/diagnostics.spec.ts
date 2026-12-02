import { expect, test, type Page } from "./test";
import { selectOption } from "./select";

async function open(page: Page, width: number, height: number) {
  await page.goto(
    "/?workshop=controls&scenario=settings-diagnostics&profile=mac",
  );
  const popup = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await popup;
  await preview.setViewportSize({ width, height });
  await expect(
    page.getByText("Preview connected", { exact: true }),
  ).toBeVisible();
  return preview;
}

async function navigateShell(preview: Page, destination: string) {
  const menu = preview.getByRole("button", {
    name: "Open navigation",
    exact: true,
  });
  if (await menu.isVisible()) await menu.click();
  await preview.getByRole("button", { name: destination, exact: true }).click();
}

for (const [width, height] of [
  [1280, 800],
  [1040, 700],
  [600, 700],
]) {
  test(`review, notice, and report a local incident at ${width}px`, async ({
    page,
  }, info) => {
    const preview = await open(page, width, height);
    const errors: string[] = [];
    const external: string[] = [];
    preview.on("pageerror", (error) => errors.push(error.message));
    const origin = new URL(preview.url()).origin;
    preview.context().on("request", (request) => {
      if (new URL(request.url()).origin !== origin)
        external.push(request.url());
    });
    const capture = async (name: string) => {
      expect(
        await preview.evaluate(() => document.documentElement.scrollWidth),
      ).toBe(width);
      if (info.project.name === "workshop-chromium") {
        await preview.mouse.move(2, 2);
        await preview.screenshot({ path: info.outputPath(`${name}.png`) });
      }
    };
    const diagnostics = preview.getByRole("button", {
      name: "Diagnostics",
      exact: true,
    });
    const preference = preview.getByRole("switch", {
      name: "Show new incident indicator",
    });
    const indicator = preview.getByRole("button", {
      name: "View new incident",
    });
    const row = preview.getByRole("button", {
      name: /Background indexing stopped/,
    });
    const detail = preview.getByRole("heading", {
      name: "Background indexing stopped",
    });
    const history = preview.getByRole("button", {
      name: "Recent incidents",
      exact: true,
    });
    const simulateFailure = page.getByRole("button", {
      name: "Simulate background failure",
    });
    await expect(
      page.getByLabel("Starting state", { exact: true }),
    ).toContainText("Recorded incidents");
    await capture("settings-entry");
    await diagnostics.click();
    await expect(preference).not.toBeChecked();
    await expect(row).toContainText("3 occurrences");
    await expect(indicator).toBeHidden();
    await capture("history");
    await row.press("Enter");
    await expect(detail).toBeFocused();
    await expect(
      preview.getByRole("heading", {
        name: "Related events · latest occurrence",
      }),
    ).toBeVisible();
    await expect(
      preview.getByText("Index update failed", { exact: true }),
    ).toBeVisible();
    await capture("detail");
    await history.click();
    await expect(row).toBeFocused();
    await simulateFailure.click();
    await expect(row).toContainText("4 occurrences");
    await expect(indicator).toBeHidden();
    await preference.press("Space");
    await expect(preference).toBeChecked();
    await expect(indicator).toBeHidden();

    await navigateShell(preview, "Documents");
    const search = preview.getByRole("searchbox");
    await search.fill("bicycle");
    await search.focus();
    await page.getByRole("button", { name: "Simulate resolved retry" }).click();
    await expect(
      page.getByRole("status").filter({ hasText: "No incident added" }),
    ).toBeVisible();
    await expect(indicator).toBeHidden();
    await simulateFailure.click();
    await expect(indicator).toBeVisible();
    await expect(preview.getByRole("dialog")).toHaveCount(0);
    await expect(search).toBeFocused();
    await search.press("End");
    await search.pressSequentially(" repair");
    await expect(search).toHaveValue("bicycle repair");
    await capture("indicator");
    await indicator.press("Enter");
    await expect(detail).toBeFocused();
    await expect(indicator).toBeHidden();
    await expect(
      preview.getByText("Search · 5 occurrences", { exact: true }),
    ).toBeVisible();

    const report = preview.getByRole("button", { name: "Report a problem" });
    const review = preview.getByRole("dialog", {
      name: "Review problem report",
    });
    const description = review.getByLabel("What were you doing? (optional)");
    const body = review.locator("pre");
    await report.press("Enter");
    await expect(description).toBeFocused();
    await expect(review.getByText("bugs@getsituate.com")).toBeVisible();
    await expect(body).toContainText("INDEX_UPDATE_ABORTED");
    await expect(body).not.toContainText("bicycle repair");
    await description.fill("I was looking for a note.");
    await expect(body).toContainText("I was looking for a note.");
    await capture("report");
    await review.getByRole("button", { name: "Cancel", exact: true }).click();
    await expect(report).toBeFocused();
    await report.click();
    await expect(description).toBeEmpty();
    await review.press("Escape");
    await expect(review).toBeHidden();
    await expect(report).toBeFocused();
    await report.click();
    await description.fill("Searching for a note.");
    const reviewed = await body.textContent();
    await review.getByRole("button", { name: "Open email draft" }).click();
    const draft = preview.getByRole("dialog", { name: "Email draft" });
    await expect(
      draft.getByRole("heading", { name: "Email draft" }),
    ).toBeFocused();
    await expect(draft.locator("pre")).toHaveText(reviewed!);
    await capture("email-draft");
    await draft.getByRole("button", { name: "Back" }).click();
    await expect(description).toHaveValue("Searching for a note.");
    await review.getByRole("button", { name: "Cancel", exact: true }).click();

    await navigateShell(preview, "Documents");
    await expect(search).toHaveValue("bicycle repair");
    await navigateShell(preview, "Settings");
    await expect(row).toBeVisible();
    await simulateFailure.click();
    await expect(indicator).toBeVisible();
    await preference.press("Space");
    await expect(preference).not.toBeChecked();
    await expect(indicator).toBeHidden();
    await expect(row).toContainText("6 occurrences");
    await simulateFailure.click();
    await expect(row).toContainText("7 occurrences");
    await expect(indicator).toBeHidden();

    await selectOption(
      page.getByLabel("Starting state", { exact: true }),
      "settings-diagnostics-empty",
    );
    await expect(
      preview.getByText("No unexpected incidents recorded."),
    ).toBeVisible();
    await expect(preference).not.toBeChecked();
    await capture("empty");
    expect(errors).toEqual([]);
    expect(external).toEqual([]);
  });
}
