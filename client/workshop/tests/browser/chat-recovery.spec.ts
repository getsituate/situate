import { expect, test, type Page } from "./test";
import { selectScenario } from "./scenarios";

async function open(page: Page, state: string, width = 1280) {
  await page.goto(`/?workshop=controls&scenario=chat-recovery-${state}`);
  const popup = page.waitForEvent("popup");
  await page.getByRole("button", { name: "Open preview", exact: true }).click();
  const preview = await popup;
  await preview.setViewportSize({ width, height: 820 });
  return preview;
}

const status = (preview: Page) => preview.locator(".recovery-status");

test("access guidance stays visible while handled failures stay in Activity", async ({
  page,
}) => {
  const preview = await open(page, "access");
  const detail = preview.getByText("Details: Start time not posted", {
    exact: true,
  });
  const guidance = preview.getByText(/Ask a board owner/);
  const evidence = status(preview).getByText("Write denied before posting.");
  await expect(guidance).toBeVisible();
  await expect(evidence).toBeHidden();
  await detail.focus();
  await preview.keyboard.press("Enter");
  await expect(detail).toBeFocused();
  await expect(evidence).toBeVisible();
  await expect(guidance).toBeVisible();
  await expect(preview.getByRole("article", { name: "Answer" })).toHaveCount(0);

  await selectScenario(page, "chat-recovery-handled");
  await expect(status(preview)).toHaveCount(0);
  await expect(preview.getByRole("article", { name: "Answer" })).toContainText(
    "The local plan says 7 pm",
  );
  const activity = preview.locator(".work-history-toggle");
  await expect(preview.locator(".history-tools:visible")).toHaveCount(0);
  await activity.click();
  await expect(preview.locator(".history-tools:visible")).toHaveCount(2);
});

test("checking the board preserves the uncertain write and performs only a read", async ({
  page,
}) => {
  const preview = await open(page, "interrupted", 460);
  await expect(status(preview)).toContainText("may already be on the board");
  const check = preview.getByRole("button", { name: "Check the board" });
  await check.focus();
  await preview.keyboard.press("Enter");
  await expect(check).toBeFocused();
  await expect(status(preview).getByRole("status")).toContainText(
    "can’t tell who posted it",
  );
  await expect(check).toHaveAttribute("aria-disabled", "true");
  await preview.locator(".work-history-toggle").click();
  const tools = preview.locator(".history-tools > summary");
  await tools.nth(0).click();
  await tools.nth(1).click();
  const calls = preview.locator(".history-call .call-label");
  await expect(calls).toHaveText([
    "board.post_start_time",
    "board.read_start_time",
  ]);
  const draft = preview.getByLabel("Message", { exact: true });
  await draft.fill("Use the confirmed time to plan the evening.");

  await preview
    .getByRole("button", { name: "Open navigation", exact: true })
    .click();
  await preview.getByRole("button", { name: "Files", exact: true }).click();
  await expect(status(preview)).toHaveCount(0);
  await preview
    .getByRole("button", { name: "Open navigation", exact: true })
    .click();
  await preview.getByRole("button", { name: "Open chat", exact: true }).click();
  await expect(draft).toHaveValue(
    "Use the confirmed time to plan the evening.",
  );
  await expect(status(preview).getByRole("status")).toContainText(
    "can’t tell who posted it",
  );
  await expect(check).toHaveAttribute("aria-disabled", "true");
  await expect(preview.getByRole("article", { name: "Answer" })).toHaveCount(0);
});

test("model recovery asks for an answer without replaying the earlier tool outcome", async ({
  page,
}) => {
  const preview = await open(page, "model");
  await expect(status(preview)).toHaveCount(1);
  await expect(preview.locator(".work-history-toggle")).toHaveCount(0);
  await preview.getByRole("button", { name: "Try answering again" }).click();
  await expect(preview.getByRole("article", { name: "Answer" })).toContainText(
    "share one passage",
  );

  await selectScenario(page, "chat-recovery-combined");
  await expect(status(preview)).toHaveCount(2);
  await expect(status(preview).nth(0)).toContainText("Couldn’t read the board");
  await expect(status(preview).nth(1)).toContainText(
    "The model was temporarily unavailable",
  );
  await preview.getByRole("button", { name: "Try answering again" }).click();
  await expect(preview.getByRole("article", { name: "Answer" })).toContainText(
    "I haven’t tried it again",
  );
  await expect(status(preview)).toHaveCount(2);
  await preview.locator(".work-history-toggle").click();
  await expect(preview.locator(".history-tools > summary")).toHaveCount(1);
  await preview.locator(".history-tools > summary").click();
  await expect(preview.locator(".history-call")).toHaveCount(1);
});

for (const width of [1440, 460]) {
  test(`development opens separately and keeps both drafts at ${width}px`, async ({
    page,
  }) => {
    const preview = await open(page, "diagnostic", width);
    const chat = preview.getByLabel("Message", { exact: true });
    const investigate = preview.getByRole("button", {
      name: "Investigate in development chat",
    });
    await chat.fill("Keep this chat draft.");
    await investigate.focus();
    await preview.keyboard.press("Enter");
    const back = preview.getByRole("button", { name: "Return to chat" });
    await expect(back).toBeFocused();
    const assignment = preview.locator(".recovery-development textarea");
    await expect(assignment).toHaveValue(
      /^Investigate the Board connector action board\.read_start_time\./,
    );
    await expect(assignment).not.toHaveValue(
      /Reading evening|Keep this chat draft/,
    );
    if (width > 760) {
      await expect(chat).toBeVisible();
      await chat.fill("Edited while development is open.");
      await expect(status(preview)).toBeVisible();
    } else {
      await expect(chat).toBeHidden();
      const menu = preview.getByRole("button", {
        name: "Open navigation",
        exact: true,
      });
      await menu.focus();
      await menu.press("Enter");
      const navigation = preview.getByRole("dialog", {
        name: "Workspace navigation",
      });
      await expect(navigation).toBeVisible();
      await navigation.press("Escape");
      await expect(menu).toBeFocused();
    }
    expect(
      await preview.evaluate(() => document.documentElement.scrollWidth),
    ).toBe(width);
    const draft = `${await assignment.inputValue()} Check the expected schema.`;
    await assignment.fill(draft);
    await back.focus();
    await preview.keyboard.press("Enter");
    await expect(investigate).toBeFocused();
    await expect(chat).toHaveValue(
      width > 760
        ? "Edited while development is open."
        : "Keep this chat draft.",
    );
    await expect(preview.getByRole("article", { name: "Answer" })).toHaveCount(
      0,
    );
    await preview.keyboard.press("Enter");
    await expect(assignment).toHaveValue(draft);
    await assignment.press("Enter");
    await expect(
      preview.getByText(/No action was rerun and nothing was changed/),
    ).toBeVisible();
    await back.click();
    await expect(investigate).toBeVisible();
    await expect(preview.getByRole("article", { name: "Answer" })).toHaveCount(
      0,
    );
  });
}
