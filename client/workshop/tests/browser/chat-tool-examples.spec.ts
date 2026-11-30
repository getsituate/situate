import { expect, test, type Page } from "./test";
import { selectOption, selectOptions } from "./select";

async function openPreview(page: Page, example = "tools-files") {
  await page.goto(`/?workshop=controls&scenario=chat-work-history-${example}`);
  const popup = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await popup;
  await preview.setViewportSize({ width: 1040, height: 900 });
  await preview.locator(".work-history-toggle").waitFor();
  return preview;
}

async function openCall(preview: Page, caption: string) {
  const label = preview
    .getByText(caption, { exact: true })
    .and(preview.locator(".call-label"));
  const group = preview.locator(".history-tools").filter({ has: label });
  if ((await group.getAttribute("open")) === null)
    await group.locator(":scope > summary").click();
  const call = group.locator(".history-call").filter({ has: label });
  if ((await call.getAttribute("open")) === null)
    await call.locator(":scope > summary").click();
  return call;
}

test("file calls show an image, paginated data, empty results, and a usable file link", async ({
  page,
}) => {
  const preview = await openPreview(page);
  await preview.setViewportSize({ width: 375, height: 800 });
  const toggle = preview.locator(".work-history-toggle");
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await toggle.click();
  const found = await openCall(preview, "workshop");
  await expect(found.locator(".call-result")).toContainText('"nextOffset": 2');
  const empty = await openCall(preview, "projector · Projects/Autumn workshop");
  await expect(empty.locator(".call-result")).toContainText('"entries": []');
  const receipt = await openCall(preview, "Receipts/OS-812.png");
  const image = receipt.getByRole("img", { name: /Stationery receipt/ });
  await expect(image).toBeVisible();
  await expect
    .poll(() => image.evaluate((img) => (img as HTMLImageElement).naturalWidth))
    .toBeGreaterThan(0);
  await expect(
    receipt.locator(".history-call-data").getByRole("heading"),
  ).toHaveText(["Result", "Input"]);
  expect(
    await preview
      .locator(".chat-scroll")
      .evaluate((el) => el.scrollWidth <= el.clientWidth),
  ).toBe(true);
  await receipt.screenshot({
    path: test.info().outputPath("read-image.png"),
    animations: "disabled",
  });
  await preview
    .getByRole("button", { name: "preparation.md", exact: true })
    .click();
  await expect(
    preview.getByRole("heading", {
      name: "A few things to prepare",
      exact: true,
    }),
  ).toBeVisible();
});

test("verified changes stay in the chat and keep their underlying tool data available", async ({
  page,
}) => {
  const preview = await openPreview(page, "tools-changes");
  await expect(preview.locator(".work-history-toggle")).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  const batch = preview.locator(".batch-tool-card");
  await expect(batch).toBeVisible();
  const batchSummary = batch.locator(".batch-files > summary");
  await expect(batchSummary).toContainText("2 files");
  await expect(batchSummary).toContainText("Completed");
  await batchSummary.click();
  const room = batch.locator("li").filter({ hasText: "/room.md" });
  await room.locator("summary").click();
  await expect(room.locator("pre")).toContainText("Set out chairs in pairs");
  await batch.locator(".batch-technical > summary").click();
  await expect(batch.locator(".history-tool-name")).toHaveText("create_batch");
  const details = batch.getByRole("region", { name: "Technical details" });
  await expect(details.locator(".call-input")).toContainText('"sourcePath"');
  expect(
    await details.evaluate((el) => el.scrollHeight > el.clientHeight),
  ).toBe(true);
  await batch.screenshot({
    path: test.info().outputPath("create-batch.png"),
    animations: "disabled",
  });
  await expect(preview.locator(".change-card")).toHaveCount(2);
  const write = preview.locator(".change-card").first();
  await expect(write.locator(".write-content")).toContainText("Find a timer.");
  const edit = preview.locator(".change-card").last();
  await expect(edit.locator(".removed")).toContainText("Find a timer.");
  await expect(edit.locator(".added")).toContainText("Bring the blue timer.");
  await edit.locator(".change-details > summary").click();
  await expect(edit.locator(".history-tool-name")).toHaveText("edit");
  await expect(edit.locator(".call-input")).toContainText('"expectedRevision"');
});

test("the workshop can switch between web, layout, plugin, and question examples", async ({
  page,
}) => {
  const preview = await openPreview(page);
  const examples = page.getByLabel("Work history example", { exact: true });
  const options = await selectOptions(examples);
  expect(
    options
      .filter((option) => option.value.startsWith("tools-"))
      .map((option) => option.value),
  ).toEqual([
    "tools-files",
    "tools-changes",
    "tools-web-shell",
    "tools-navigation",
    "tools-plugins",
    "tools-questions",
  ]);
  const expand = async () => {
    const toggle = preview.locator(".work-history-toggle");
    if ((await toggle.getAttribute("aria-expanded")) === "false")
      await toggle.click();
  };

  await selectOption(examples, "tools-web-shell");
  await expect(
    preview.getByText(/Look up the library’s workshop room/),
  ).toBeVisible();
  await expand();
  const web = await openCall(preview, "northbank.example/rooms");
  await expect(web.locator(".call-result")).toContainText(
    "The side room seats 12",
  );
  const shell = await openCall(preview, "shell");
  await expect(shell.locator(".call-result")).toContainText('"stdout"');
  await expect(shell.locator(".call-input")).toContainText("printf");

  await selectOption(examples, "tools-navigation");
  await expect(
    preview.getByText(/Find the workshop invitation chat/),
  ).toBeVisible();
  await expand();
  const layout = await openCall(preview, "change_workspace_layout");
  await expect(layout.locator(".call-input")).toContainText(
    '"action": "rename_tab"',
  );
  await expect(layout.locator(".call-result")).toContainText(
    '"status": "applied"',
  );

  await selectOption(examples, "tools-plugins");
  await expect(
    preview.getByText(/Update my status-report plugin/),
  ).toBeVisible();
  await expand();
  const plugin = await openCall(
    preview,
    "plugin_1b19f884c467e825_sendStatusReport",
  );
  await expect(plugin.locator(".call-plugin")).toHaveText(
    "Gmail status report",
  );
  await expect(plugin.locator(".call-state")).toHaveText("Failed");
  await expect(plugin.locator(".call-prose")).toContainText(
    "No matching Gmail account",
  );
  await plugin.screenshot({
    path: test.info().outputPath("plugin-tool.png"),
    animations: "disabled",
  });

  await selectOption(examples, "tools-questions");
  const dock = preview.locator(".question-dock");
  await expect(dock).toContainText(
    "Which note should hold the materials list?",
  );
  await expand();
  const rejected = await openCall(preview, "ask_question");
  await expect(rejected.locator(".call-state")).toHaveText("Failed");
  await dock
    .getByRole("button", { name: "Use the preparation note", exact: true })
    .click();
  await expect(dock).toHaveCount(0);
  await expect(
    preview.getByText("I’ll use that note for the plan.", { exact: true }),
  ).toBeVisible();
});
