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

test("the same failed lookup only adds an access explanation when it was recorded", async ({
  page,
}) => {
  const preview = await open(page, "unknown");
  const activity = preview.locator(".work-history-toggle");
  const message = "Find the start time in the shared reading board.";
  const failure = "Couldn’t read the board.";
  const action = preview.locator(".history-call .call-label");
  const historyTools = preview.locator(".history-tools > summary");
  await expect(preview.getByText(message, { exact: true })).toBeVisible();
  const label = status(preview).locator(".recovery-label");
  await expect(label).toHaveText(failure);
  const marker = status(preview).locator(".recovery-icon");
  await expect(marker).toBeVisible();
  await expect(marker).toHaveAttribute("aria-hidden", "true");
  await activity.focus();
  await activity.press("Enter");
  await expect(activity).toBeFocused();
  await historyTools.click();
  await expect(action).toHaveText("board.read_start_time");
  const callDetails = preview.locator(".history-call > summary");
  const result = preview.locator(".history-call .call-result");
  await callDetails.press("Enter");
  await expect(result).toHaveCount(0);

  await selectScenario(page, "chat-recovery-access");
  await expect(preview.getByText(message, { exact: true })).toBeVisible();
  await expect(label).toHaveText(`${failure} Read access was denied.`);
  await expect(activity).toHaveAttribute("aria-expanded", "false");
  await activity.click();
  await historyTools.click();
  await expect(action).toHaveText("board.read_start_time");
  await callDetails.press("Enter");
  await expect(result).toContainText("Read access was denied.");
  await expect(preview.getByRole("article", { name: "Answer" })).toHaveCount(0);
});

for (const { state, action, evidence, finding } of [
  {
    state: "unknown",
    action: "board.read_start_time",
    evidence: "no reason was recorded",
    finding: "The result doesn’t show where the lookup failed.",
  },
  {
    state: "access",
    action: "board.read_start_time",
    evidence: "Read access was denied.",
    finding: "Check which connection the lookup uses",
  },
  {
    state: "no-readback",
    action: "board.post_start_time",
    evidence: "The action started, but no result was recorded.",
    finding:
      "Check whether the board service offers an activity log or a receipt.",
  },
]) {
  test(`${state} opens an investigation with only available evidence`, async ({
    page,
  }) => {
    const preview = await open(page, state);
    const controls = status(preview).getByRole("button");
    await expect(controls).toHaveText("Investigate in development chat");
    await controls.click();
    const development = preview.locator(".recovery-development");
    const assignment = development.locator("textarea");
    const draft = await assignment.inputValue();
    expect(draft).toContain(`Investigate ${action} (Board connector).`);
    expect(draft).toContain(evidence);
    expect(draft).toContain("Don’t rerun the action or make changes.");
    expect(draft).not.toContain("Reading evening");
    expect(draft).not.toContain("start-time field");
    if (state !== "access") expect(draft).not.toContain("access was denied");
    await expect(development.getByText(finding, { exact: false })).toHaveCount(
      0,
    );
    await assignment.press("Enter");
    await expect(
      development.getByText(finding, { exact: false }),
    ).toBeVisible();
  });
}

test("a handled failure stays in Activity", async ({ page }) => {
  const preview = await open(page, "handled");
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
    "Who posted it is unknown",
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
    "Who posted it is unknown",
  );
  await expect(check).toHaveAttribute("aria-disabled", "true");
  await expect(preview.getByRole("article", { name: "Answer" })).toHaveCount(0);
});

test("Continue resumes the interrupted response in the same conversation", async ({
  page,
}) => {
  const preview = await open(page, "model");
  await expect(status(preview)).toHaveCount(1);
  await expect(preview.locator(".work-history-toggle")).toHaveCount(0);
  await expect(status(preview)).toContainText("Response interrupted.");
  await expect(status(preview)).not.toContainText(/unavailable|timeout/i);
  const draft = preview.getByLabel("Message", { exact: true });
  await draft.fill("Keep the opening short.");
  const resume = preview.getByRole("button", { name: "Continue", exact: true });
  await resume.click();
  await expect(draft).toHaveValue("Keep the opening short.");
  await expect(preview.getByRole("article", { name: "Answer" })).toContainText(
    "share one passage",
  );

  await selectScenario(page, "chat-recovery-combined");
  const lines = status(preview).locator(".recovery-line");
  await expect(lines).toHaveCount(2);
  await expect(lines.nth(0)).toContainText("Couldn’t read the board.");
  await expect(lines.nth(1)).toContainText("Response interrupted.");
  await expect(
    lines.nth(0).getByRole("button", { name: "Continue", exact: true }),
  ).toHaveCount(0);
  await lines
    .nth(1)
    .getByRole("button", { name: "Continue", exact: true })
    .click();
  await expect(preview.getByRole("article", { name: "Answer" })).toContainText(
    "I couldn’t verify the start time from the board lookup.",
  );
  await expect(lines).toHaveCount(2);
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
      /^Investigate board\.read_start_time \(Board connector\)\. The response was missing the start-time field\./,
    );
    await expect(assignment).not.toHaveValue(
      /Reading evening|Keep this chat draft/,
    );
    if (width > 760) {
      await expect(chat).toBeVisible();
      const bounds = await preview
        .locator(".chat-recovery-panes")
        .evaluate((container) => {
          const original = container
            .querySelector(".chat-mode-surface")!
            .getBoundingClientRect();
          const development = container
            .querySelector(".recovery-development")!
            .getBoundingClientRect();
          return {
            originalRight: original.right,
            developmentLeft: development.left,
            originalTop: original.top,
            developmentTop: development.top,
          };
        });
      expect(bounds.developmentLeft).toBeGreaterThanOrEqual(
        bounds.originalRight,
      );
      expect(bounds.developmentTop).toBe(bounds.originalTop);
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
