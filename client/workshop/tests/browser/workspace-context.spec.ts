import { expect, test, type Page } from "./test";

async function open(page: Page, scenario: string, width = 1280) {
  await page.goto(`/?workshop=controls&scenario=${scenario}&profile=mac`);
  const popup = page.waitForEvent("popup");
  await button(page, "Open preview").click();
  const preview = await popup;
  await preview.setViewportSize({ width, height: width < 800 ? 680 : 860 });
  await expect(
    preview.getByRole("heading", { name: "Workspace context" }),
  ).toBeVisible();
  return preview;
}
const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const composer = (page: Page) =>
  page.getByRole("textbox", { name: "Message", exact: true });
const region = (page: Page, name: string) =>
  page.getByRole("region", { name, exact: true });

test("opens separate unsent chats with the matching document and keeps earlier drafts", async ({
  page,
}, info) => {
  const preview = await open(page, "settings-workspace-context");
  await expect(region(preview, "About you").locator(".markdown")).toContainText(
    "community garden",
  );
  await expect(
    region(preview, "Working method").getByRole("listitem"),
  ).toHaveCount(2);
  await preview.screenshot({ path: info.outputPath("workspace-context.png") });

  await button(preview, "Edit in chat: Working method").click();
  await expect(composer(preview)).toHaveValue(/review my working rules/);
  await expect(composer(preview)).toBeFocused();
  await composer(preview).fill("Leave this working rule draft here.");
  await expect(button(preview, "Open About you")).toHaveCount(0);
  await button(preview, "Open Working method").click();
  await expect(
    preview.getByRole("heading", { name: "Working method", exact: true }),
  ).toBeFocused();

  await button(preview, "Edit in chat: About you").click();
  await expect(composer(preview)).toHaveValue(/update how I describe my work/);
  await expect(composer(preview)).toBeFocused();
  await expect(button(preview, "Open About you")).toBeVisible();
  await expect(button(preview, "Open Working method")).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("workspace-context-chat.png"),
  });
  await button(preview, "Remove reference to About you").click();
  await expect(button(preview, "Open About you")).toHaveCount(0);
  await expect(composer(preview)).toBeFocused();

  const tabs = preview.getByRole("tab");
  await expect(tabs).toHaveCount(3);
  await preview
    .getByRole("tab", { name: "Working method", exact: true })
    .click();
  await expect(composer(preview)).toHaveValue(
    "Leave this working rule draft here.",
  );
  await expect(button(preview, "Open Working method")).toBeVisible();
});

test("edits Markdown directly and opens a starter chat for a missing document", async ({
  page,
}, info) => {
  const preview = await open(page, "settings-workspace-context-empty", 390);
  await expect(region(preview, "About you")).toContainText(
    "No description yet.",
  );
  await expect(region(preview, "Working method")).toContainText(
    "No working rules yet.",
  );
  await preview.screenshot({
    path: info.outputPath("workspace-context-narrow.png"),
  });

  await button(preview, "Edit About you").click();
  const source = preview
    .getByRole("dialog")
    .getByRole("textbox", { name: "About you" });
  await expect(source).toBeFocused();
  await source.fill("I keep **meeting notes** here.");
  await preview.mouse.click(5, 5);
  await expect(source).toHaveValue("I keep **meeting notes** here.");
  await button(preview, "Cancel").click();
  await expect(region(preview, "About you")).toContainText(
    "No description yet.",
  );
  await expect(button(preview, "Edit About you")).toBeFocused();
  await button(preview, "Edit About you").click();
  await source.fill("I keep **meeting notes** here.");
  await button(preview, "Save").click();
  await expect(region(preview, "About you").locator("strong")).toHaveText(
    "meeting notes",
  );
  await expect(region(preview, "Working method")).toContainText(
    "No working rules yet.",
  );

  await button(preview, "Write in chat: Working method").click();
  await expect(composer(preview)).toHaveValue(/write a working rule/);
  await expect(button(preview, "Open Working method")).toHaveCount(0);
  await expect(composer(preview)).toBeInViewport({ ratio: 1 });
});
