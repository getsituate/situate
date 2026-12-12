import { expect, test, type Page } from "./test";
import { filesFixture, workspaceAboutFixturePath } from "./files-fixture";
import {
  garden,
  iosGarden,
  nativeRequests,
  shellState,
  workspaceFixture,
} from "./workspace-fixture";

test.use({ localizationMode: "real" });
const heading = (page: Page) =>
  page.getByRole("heading", { name: "First steps in Situate" });
const composer = (page: Page) =>
  page.getByRole("textbox", { name: "Message", exact: true });
async function openWorkspace(
  page: Page,
  files?: Parameters<typeof filesFixture>[1],
  started: Record<string, string> = {},
) {
  await page.setViewportSize(
    files?.ios ? { width: 320, height: 680 } : { width: 1440, height: 900 },
  );
  const workspace = {
    aiConnection: { provider: "openai", endpoint: null },
    aiModel: "gpt-5.4",
    firstSteps: {
      [files?.ios ? iosGarden.id : garden.id]: {
        stage: "complete" as const,
        context: "I keep notes about the garden.",
        showSuggestions: true,
        started,
      },
    },
  };
  if (files) await filesFixture(page, { ...files, workspace });
  else await workspaceFixture(page, shellState, workspace);
  await page.goto("/");
  await expect(
    files?.language === "de"
      ? page.getByRole("heading", { name: "Erste Schritte in Situate" })
      : heading(page),
  ).toBeVisible();
}
const pick = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const methodPath = ".situate/working-method.md";
const guide = (page: Page) => page.locator(".guide-overlay:popover-open");
const workspaceContext = (page: Page) =>
  page.getByRole("heading", { name: "Workspace context", exact: true });
async function methodWrites(page: Page) {
  return page.evaluate(
    (path) =>
      window.__filesTest.calls.filter(
        (call) =>
          call.path === path &&
          (call.operation === "create" || call.operation === "save"),
      ),
    methodPath,
  );
}

async function showMoreSuggestions(page: Page) {
  const more = pick(page, "More suggestions");
  if ((await more.getAttribute("aria-expanded")) !== "true") await more.click();
}

async function openSettings(page: Page, name: string) {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name }).click();
}

test("starting notes import first keeps the working-method suggestion", async ({
  page,
}) => {
  await openWorkspace(page);
  await page.setViewportSize({ width: 320, height: 680 });
  const method = pick(page, "Teach Situate how you work");
  const notes = pick(page, "Import existing notes");
  await expect(pick(page, "More suggestions")).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(method).toBeInViewport({ ratio: 1 });
  await expect(notes).toBeInViewport({ ratio: 1 });

  await notes.click();
  await expect(composer(page)).toHaveValue(
    /^I’d like to bring some of my existing notes/,
  );
  await expect(composer(page)).toBeFocused();
  expect(await nativeRequests(page)).toEqual([]);

  await page
    .getByRole("button", { name: /^Import existing notes 2 tabs$/ })
    .click();
  await page
    .getByRole("dialog", { name: "All tabs" })
    .locator(".tab-sheet-select:not([aria-current])")
    .click();
  await expect(method).toBeVisible();
  await expect(notes).toHaveCount(0);
  await method.click();
  await expect(
    guide(page).getByRole("heading", {
      name: "Teach Situate a working rule",
    }),
  ).toBeVisible();
});

test("a suggestion opens a focused, unsent draft and keeps the original draft", async ({
  page,
}) => {
  await openWorkspace(page);
  await composer(page).fill("Remember to order seed packets.");
  await pick(page, "More suggestions").click();
  await page
    .getByRole("button", { name: "Connect email", exact: true })
    .click();
  await expect(composer(page)).toHaveValue(/^How do I connect my email/);
  await expect(composer(page)).toBeFocused();
  await expect(heading(page)).toHaveCount(0);
  expect(await nativeRequests(page)).toEqual([]);

  await page.getByRole("tab").first().click();
  await expect(composer(page)).toHaveValue("Remember to order seed packets.");
  await expect(heading(page)).toBeVisible();
  await showMoreSuggestions(page);
  await expect(
    page
      .getByRole("region", { name: "First steps in Situate" })
      .getByRole("button", { name: "Connect email", exact: true }),
  ).toHaveCount(0);
});

for (const [label, prompt] of [
  ["Explore what plugins can do", /^What can I do with plugins in Situate/],
  ["Design your own theme", /What are two or three styles you’d suggest\?/],
] as const) {
  test(`${label} opens an unsent draft in plugin development`, async ({
    page,
  }) => {
    await openWorkspace(page);
    await pick(page, "More suggestions").click();
    await page.getByRole("button", { name: label, exact: true }).click();
    await expect(page.locator(".development-mode-label")).toHaveText(
      "Plugin development",
    );
    await expect(composer(page)).toHaveValue(prompt);
    await expect(composer(page)).toBeFocused();
    expect(await nativeRequests(page)).toEqual([]);
    await page.getByRole("tab").first().click();
    await expect(heading(page)).toBeVisible();
    await showMoreSuggestions(page);
    await expect(
      page
        .getByRole("region", { name: "First steps in Situate" })
        .getByRole("button", { name: label, exact: true }),
    ).toHaveCount(0);
  });
}

test(
  "Appearance restores hidden suggestions and the composer works at a narrow width",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await openWorkspace(page);
    await page.getByRole("button", { name: "Don’t show again" }).click();
    await expect(heading(page)).toHaveCount(0);
    await expect(composer(page)).toBeFocused();
    await openSettings(page, "Appearance");
    const toggle = page.getByRole("switch", { name: "Show first steps" });
    await expect(toggle).not.toBeChecked();
    await visual.capture("onboarding.first-steps.hidden-in-appearance");
    await toggle.check();
    await expect(toggle).toBeChecked();
    await page.getByLabel("New chat", { exact: true }).click();
    await page.setViewportSize({ width: 320, height: 680 });
    await expect(heading(page)).toBeVisible();
    await expect(composer(page)).toBeInViewport({ ratio: 1 });
    await visual.capture("onboarding.first-steps.narrow-chat");
    const card = page.getByRole("button", {
      name: "Teach Situate how you work",
      exact: true,
    });
    const bounds = await card.boundingBox();
    expect(bounds!.x).toBeGreaterThanOrEqual(0);
    expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(320);
    await composer(page).fill("Find my planting notes.");
    await expect(composer(page)).toHaveValue("Find my planting notes.");
  },
);

test(
  "the guide shows the working method in Settings and opens an unsent draft without creating a file",
  {
    tag: "@visual-desktop",
  },
  async ({ page, visual }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await openWorkspace(page, {});
    await composer(page).fill("Order seed packets.");
    const start = pick(page, "Teach Situate how you work");
    await start.click();
    await expect(
      guide(page).getByRole("heading", {
        name: "Teach Situate a working rule",
      }),
    ).toBeFocused();
    expect(await methodWrites(page)).toEqual([]);
    await visual.capture("onboarding.working-method.intro");
    await page.mouse.click(10, 10);
    await expect(guide(page)).toBeVisible();
    await page.keyboard.press("Shift+Tab");
    await expect(pick(page, "Show me")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(workspaceContext(page)).toBeVisible();
    await expect(
      guide(page).getByRole("heading", { name: "Your working method" }),
    ).toBeVisible();
    await expect(page.getByText("No working rules yet.")).toBeVisible();
    const ring = guide(page).locator(".guide-ring");
    await expect
      .poll(() =>
        ring.evaluate((outline) => {
          const aperture = outline.getBoundingClientRect();
          const content = document.querySelector(
            "[data-working-method-document]",
          )!;
          const target = content.getBoundingClientRect();
          const section = content.parentElement!.getBoundingClientRect();
          const panel = document
            .querySelector(".guide-panel")!
            .getBoundingClientRect();
          return {
            padding: [
              target.left - aperture.left,
              target.top - aperture.top,
              aperture.right - target.right,
              aperture.bottom - target.bottom,
            ].map(Math.round),
            excludesDivider: aperture.top > section.top + 1,
            separatesPanel: aperture.left - panel.right >= 13,
          };
        }),
      )
      .toEqual({
        padding: [12, 12, 12, 12],
        excludesDivider: true,
        separatesPanel: true,
      });
    expect(await methodWrites(page)).toEqual([]);
    await visual.capture("onboarding.working-method.settings");
    await pick(page, "Open chat draft").click();
    await expect(guide(page)).toHaveCount(0);
    await expect(composer(page)).toBeFocused();
    await expect(composer(page)).toHaveValue(
      /^Help me define a working method for this workspace\. First, ask me how I work today/,
    );
    await expect(page.locator(".development-mode-label")).toHaveCount(0);
    expect(await nativeRequests(page)).toEqual([]);
    await page.getByRole("tab").first().click();
    await pick(page, "Back in this pane").click();
    await expect(heading(page)).toBeVisible();
    await expect(start).toHaveCount(0);
    await expect(page.locator('[data-first-step="captureTask"]')).toBeVisible();
  },
);

test(
  "the task guide leaves the composer empty and a saved task unlocks a plugin development draft",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await openWorkspace(
      page,
      {
        extraFiles: {
          "Checklist.md": "- [ ] A checklist item without a task identity.",
        },
      },
      { workingMethod: "saved-method-draft" },
    );
    const createTask = pick(page, "Create a task");
    await expect(createTask).toBeVisible();
    await expect(pick(page, "More suggestions")).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await createTask.click();
    await expect(
      guide(page).getByRole("heading", { name: "Create a task" }),
    ).toBeVisible();
    await expect(guide(page).locator(".guide-ring")).not.toHaveAttribute(
      "d",
      "",
    );
    await expect(guide(page)).toContainText(
      "Ask the venue if the hall is available",
    );
    await visual.capture("onboarding.task-capture.guide");
    await pick(page, "Try it").click();
    await expect(guide(page)).toHaveCount(0);
    await expect(composer(page)).toBeFocused();
    await expect(composer(page)).toHaveValue("");
    await composer(page).fill("Create a task to call the venue.");
    await pick(page, "New chat").first().click();
    await expect(createTask).toBeVisible();
    await expect(pick(page, "Build your own task view")).toHaveCount(0);
    expect(await nativeRequests(page)).toEqual([]);

    await page.evaluate(() =>
      window.__filesTest.external(
        "Summer party.md",
        "- [ ] Call the venue. <!-- situate-task-id: b5c1a21b-b1b4-4957-b1da-2a6d92cad63a -->",
      ),
    );
    await pick(page, "New chat").first().click();
    const createView = page
      .getByRole("region", { name: "First steps in Situate" })
      .getByRole("button", { name: "Build your own task view", exact: true });
    await expect(createView).toBeVisible();
    await expect(createTask).toHaveCount(0);
    await visual.capture("onboarding.first-steps.task-view");
    await createView.click();
    await expect(page.locator(".development-mode-label")).toHaveText(
      "Plugin development",
    );
    await expect(composer(page)).toBeFocused();
    await expect(composer(page)).toHaveValue(
      /sidebar view that shows just the open tasks.*What could that look like\?/,
    );
    expect(await nativeRequests(page)).toEqual([]);
    await pick(page, "New chat").first().click();
    await expect(heading(page)).toBeVisible();
    await expect(createView).toHaveCount(0);
    await expect(pick(page, "More suggestions")).toBeVisible();
  },
);

test(
  "after the working method, three recommendations can be dismissed individually",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await openWorkspace(page, undefined, { workingMethod: "saved-method" });
    const recommended = page
      .getByRole("region", { name: "First steps in Situate" })
      .locator(".method-entry");
    await expect(recommended).toHaveText([
      "Create a task",
      "Import existing notes",
      "Design your own theme",
    ]);
    await expect(pick(page, "More suggestions")).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await visual.capture("onboarding.first-steps.parallel");
    await page.setViewportSize({ width: 320, height: 680 });
    await expect(composer(page)).toBeInViewport({ ratio: 1 });
    await expect(recommended.last()).toBeInViewport();
    await visual.capture("onboarding.first-steps.parallel-narrow");
    await page.setViewportSize({ width: 1440, height: 900 });

    await pick(page, "Dismiss suggestion: Import existing notes").click();
    await expect(recommended).toHaveText([
      "Create a task",
      "Design your own theme",
    ]);
    await expect(recommended.first()).toBeFocused();
    await pick(page, "Dismiss suggestion: Create a task").click();
    await expect(recommended).toHaveText("Design your own theme");
    await showMoreSuggestions(page);
    await pick(page, "Dismiss suggestion: Connect email").click();
    await expect(pick(page, "Connect email")).toHaveCount(0);
    await expect(pick(page, "Connect documents")).toBeVisible();

    await page.reload();
    await expect(recommended).toHaveText("Design your own theme");
    await showMoreSuggestions(page);
    for (const label of [
      "Import existing notes",
      "Create a task",
      "Connect email",
      "Plan my week",
    ])
      await expect(pick(page, label)).toHaveCount(0);
    for (const label of [
      "Design your own theme",
      "Connect documents",
      "Explore what plugins can do",
    ])
      await pick(page, `Dismiss suggestion: ${label}`).click();
    await expect(heading(page)).toHaveCount(0);
    await expect(composer(page)).toBeFocused();
    await expect(page.getByRole("tab")).toHaveCount(1);
    expect(await nativeRequests(page)).toEqual([]);
  },
);

test(
  "after the task view, every remaining step is recommended without opening more suggestions",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await openWorkspace(page, undefined, {
      workingMethod: "saved-method",
      taskView: "saved-task-view",
    });
    const recommended = page
      .getByRole("region", { name: "First steps in Situate" })
      .locator(".method-entry");
    const labels = [
      "Import existing notes",
      "Design your own theme",
      "Connect email",
      "Connect documents",
      "Explore what plugins can do",
    ];
    for (const [index, label] of labels.entries()) {
      await expect(recommended).toHaveText(label);
      if (index === 0) {
        await expect(pick(page, "More suggestions")).toHaveAttribute(
          "aria-expanded",
          "false",
        );
        await visual.capture("onboarding.first-steps.after-task-view");
      }
      await recommended.click();
      await expect(composer(page)).toBeFocused();
      await expect(composer(page)).not.toHaveValue("");
      await pick(page, "New chat").first().click();
    }
    await expect(heading(page)).toHaveCount(0);
    await expect(pick(page, "More suggestions")).toHaveCount(0);
    expect(await nativeRequests(page)).toEqual([]);
  },
);

test("existing tasks let a German workspace go straight to a tailored task view", async ({
  page,
}) => {
  await openWorkspace(
    page,
    {
      language: "de",
      extraFiles: {
        "Sommerfest.md":
          "- [ ] Beim Veranstaltungsort anrufen. <!-- situate-task-id: b5c1a21b-b1b4-4957-b1da-2a6d92cad63a -->",
      },
    },
    { workingMethod: "saved-method-draft" },
  );
  await expect(pick(page, "Lege eine Aufgabe an")).toHaveCount(0);
  await pick(page, "Bau dir eine eigene Aufgabenansicht").click();
  await expect(page.locator(".development-mode-label")).toHaveText(
    "Plugin-Entwicklung",
  );
  const draft = page.getByRole("textbox", { name: "Nachricht", exact: true });
  await expect(draft).toHaveValue(
    /^Ich hätte gern eine Ansicht in der Seitenleiste/,
  );
  await expect(draft).toBeFocused();
  expect(await nativeRequests(page)).toEqual([]);
});

test("the German working-method draft asks about the user's current work before proposing a method", async ({
  page,
}) => {
  await openWorkspace(page, { language: "de" });
  await pick(page, "Situate deine Arbeitsweise beibringen").click();
  await pick(page, "Zeig es mir").click();
  await pick(page, "Chatentwurf öffnen").click();
  await expect(
    page.getByRole("textbox", { name: "Nachricht", exact: true }),
  ).toHaveValue(
    /^Hilf mir, eine Arbeitsweise für diesen Arbeitsbereich festzulegen\. Frag mich zuerst/,
  );
  expect(await methodWrites(page)).toEqual([]);
  expect(await nativeRequests(page)).toEqual([]);
});

test("in German the guide revisits saved rules without writing and drafts in German", async ({
  page,
}) => {
  const rule = "Neue Ideen gehören in die passende Projektnotiz.";
  await openWorkspace(page, {
    language: "de",
    extraFiles: { [methodPath]: rule },
  });
  await pick(page, "Situate deine Arbeitsweise beibringen").click();
  await pick(page, "Zeig es mir").click();
  await expect(
    page.getByRole("heading", { name: "Arbeitsbereichskontext" }),
  ).toBeVisible();
  await expect(page.getByText(rule, { exact: true })).toBeVisible();
  await pick(page, "Chatentwurf öffnen").click();
  await expect(
    page.getByRole("textbox", { name: "Nachricht", exact: true }),
  ).toHaveValue(/^Welche Regeln gelten hier gerade für meine Arbeitsweise/);
  expect(await methodWrites(page)).toEqual([]);
  expect(await nativeRequests(page)).toEqual([]);
});

test("iOS Documents edits About you from the navigation drawer", async ({
  page,
}) => {
  await openWorkspace(page, { ios: true });
  await pick(page, "Open navigation").click();
  await openSettings(page, "Workspace context");
  await pick(page, "Edit source: About you").click();
  const source = page.getByRole("textbox", { name: "Markdown source" });
  await expect(source).toHaveValue("I keep notes about the garden.");
  await source.fill("I track **seed orders**.");
  await pick(page, "Back to Workspace context").click();
  await expect(page.locator(".workspace-document-body strong")).toHaveText(
    "seed orders",
  );
  await expect(
    page.getByRole("heading", { name: "About you", exact: true }),
  ).toBeFocused();
});

test("iOS Documents reopens suggestions from Appearance and guides through Workspace context @visual-mobile", async ({
  page,
  visual,
}) => {
  await openWorkspace(page, { ios: true });
  await expect(heading(page)).toBeVisible();
  await expect(page.locator(".first-steps .intro img")).toHaveCount(0);
  await visual.capture("onboarding.ios.first-steps");
  await pick(page, "Don’t show again").click();
  await expect(heading(page)).toHaveCount(0);
  await pick(page, "Open navigation").click();
  await openSettings(page, "Appearance");
  const toggle = page.getByRole("switch", { name: "Show first steps" });
  await expect(toggle).not.toBeChecked();
  await toggle.check();
  await expect(toggle).toBeChecked();
  await pick(page, "Open navigation").click();
  await page.getByLabel("New chat", { exact: true }).click();
  await pick(page, "Teach Situate how you work").click();
  await pick(page, "Show me").click();
  await expect(workspaceContext(page)).toBeVisible();
  await expect(pick(page, "Open chat draft")).toBeInViewport({ ratio: 1 });
  await expect(guide(page).locator(".guide-ring")).toBeVisible();
  await visual.capture("onboarding.ios.working-method");
  await pick(page, "Open chat draft").click();
  await expect(composer(page)).toHaveValue(/^Help me define a working method/);
  expect(await methodWrites(page)).toEqual([]);
  expect(await nativeRequests(page)).toEqual([]);
});

test("the guide can close before drafting in a narrow pane", async ({
  page,
}) => {
  await openWorkspace(page, {});
  await page.setViewportSize({ width: 320, height: 680 });
  await pick(page, "Teach Situate how you work").click();
  await pick(page, "Show me").click();
  await expect(workspaceContext(page)).toBeVisible();
  await expect(pick(page, "Open chat draft")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(guide(page)).toHaveCount(0);
  await expect(workspaceContext(page)).toBeVisible();
  expect(await methodWrites(page)).toEqual([]);
  expect(await nativeRequests(page)).toEqual([]);
});

test("a rejected creation stays in Settings and opens the standard error dialog", async ({
  page,
}) => {
  await openWorkspace(page, { failCreate: true });
  await openSettings(page, "Workspace context");
  await pick(page, "Create Working method").click();
  const error = page.getByRole("alert").filter({ hasText: /read-only/ });
  await expect(error).toBeVisible();
  await pick(page, "Dismiss").click();
  await expect(pick(page, "Create Working method")).toBeVisible();
  await expect(
    page.getByRole("textbox", { name: "Markdown source" }),
  ).toHaveCount(0);
  await expect(page.getByRole("tab")).toHaveCount(1);
});

test("creates a working method only after the explicit create action and autosaves its first edit", async ({
  page,
}) => {
  await openWorkspace(page, {});
  await openSettings(page, "Workspace context");
  await expect(pick(page, "Create Working method")).toBeVisible();
  expect(await methodWrites(page)).toEqual([]);
  await pick(page, "Create Working method").click();
  const source = page.getByRole("textbox", { name: "Markdown source" });
  await expect(source).toBeFocused();
  await page.evaluate(() => window.__filesTest.holdFileRequest("save"));
  try {
    await source.fill("Keep **meeting notes** with the project.");
    await pick(page, "Back to Workspace context").click();
    await expect(source).toBeVisible();
    await expect(source).not.toBeEditable();
  } finally {
    await page.evaluate(() => window.__filesTest.releaseFileRequest());
  }
  await expect(page.getByText("meeting notes", { exact: true })).toBeVisible();
  expect(await methodWrites(page)).toEqual([
    expect.objectContaining({ operation: "create", text: "" }),
    expect.objectContaining({
      operation: "save",
      text: "Keep **meeting notes** with the project.",
    }),
  ]);
});

test(
  "opens both document chats with only their references and preserves typed drafts",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await openWorkspace(page, {
      extraFiles: { [methodPath]: "Keep notes with the project." },
    });
    await openSettings(page, "Workspace context");
    await expect(
      page.getByText("I keep notes about the garden.", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByText("Keep notes with the project.", { exact: true }),
    ).toBeVisible();
    await visual.capture("settings.workspace-context.documents");
    await page.setViewportSize({ width: 390, height: 680 });
    await expect(pick(page, "Edit in chat: Working method")).toBeInViewport({
      ratio: 1,
    });
    await expect(workspaceContext(page)).toBeInViewport({ ratio: 1 });
    await visual.capture("settings.workspace-context.narrow");
    await page.setViewportSize({ width: 1440, height: 900 });
    await pick(page, "Edit in chat: Working method").click();
    await expect(composer(page)).toBeFocused();
    await expect(composer(page)).toHaveValue("");
    await expect(pick(page, "Open About you")).toHaveCount(0);
    const methodReference = pick(page, "Open Working method");
    await expect(methodReference).toBeVisible();
    await composer(page).fill("An unsent note about these rules.");
    await methodReference.click();
    await expect(workspaceContext(page)).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "Working method", exact: true }),
    ).toBeFocused();
    await pick(page, "Edit in chat: About you").click();
    await expect(composer(page)).toBeFocused();
    await expect(composer(page)).toHaveValue("");
    await expect(heading(page)).toHaveCount(0);
    await expect(pick(page, "Open About you")).toBeVisible();
    await expect(pick(page, "Open Working method")).toHaveCount(0);
    await visual.capture("settings.workspace-context.chat");
    await page.getByRole("tab").nth(1).click();
    await pick(page, "Back in this pane").click();
    await expect(composer(page)).toHaveValue(
      "An unsent note about these rules.",
    );
    expect(await nativeRequests(page)).toEqual([]);
  },
);

test("an empty working method opens a blank chat without creating a document", async ({
  page,
}) => {
  await openWorkspace(page, {});
  await openSettings(page, "Workspace context");
  await pick(page, "Write in chat: Working method").click();
  await expect(composer(page)).toBeFocused();
  await expect(composer(page)).toHaveValue("");
  await expect(pick(page, "Open Working method")).toHaveCount(0);
  expect(await methodWrites(page)).toEqual([]);
  expect(await nativeRequests(page)).toEqual([]);
});

test(
  "edits Markdown and reads the formatted result without leaving Settings",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await openWorkspace(page, {});
    await openSettings(page, "Workspace context");
    const description = "Garden notes and **seed orders**.";
    await pick(page, "Edit source: About you").click();
    const source = page.getByRole("textbox", { name: "Markdown source" });
    await expect(source).toHaveValue("I keep notes about the garden.");
    await expect(source).toBeFocused();
    await expect(page.getByRole("tab", { name: "Settings" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByRole("tab")).toHaveCount(1);
    await expect(page.locator(".file-browser")).toHaveCount(0);

    await source.fill(description);
    await pick(page, "Read").click();
    const content = page.locator(".document-pane article.markdown");
    await expect(content.locator("strong")).toHaveText("seed orders");
    await expect(page.getByText("Saved", { exact: true })).toBeVisible();
    await visual.capture("settings.workspace-context.read");

    await page.setViewportSize({ width: 390, height: 680 });
    await pick(page, "Edit source").click();
    await expect(source).toBeFocused();
    await expect(source).toHaveValue(description);
    await expect(
      pick(page, "Read").getByText("Read", { exact: true }),
    ).toBeVisible();
    await visual.capture("settings.workspace-context.source-narrow");

    await pick(page, "Back to Workspace context").click();
    await expect(page.locator(".workspace-document-body strong")).toHaveText(
      "seed orders",
    );
    await expect(
      page.getByRole("heading", { name: "About you", exact: true }),
    ).toBeFocused();
    await page.reload();
    await page.setViewportSize({ width: 1440, height: 900 });
    await openSettings(page, "Workspace context");
    await expect(page.locator(".workspace-document-body strong")).toHaveText(
      "seed orders",
    );
    await pick(page, "Edit source: About you").click();
    await source.clear();
    await pick(page, "Back to Workspace context").click();
    await expect(page.getByText("No description yet.")).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(
          (path) =>
            window.__filesTest.calls.some(
              (call) =>
                call.operation === "save" &&
                call.path === path &&
                call.text === "",
            ),
          workspaceAboutFixturePath,
        ),
      )
      .toBe(true);
  },
);

test("failed autosave retains the draft and keeps recovery inside Settings", async ({
  page,
}) => {
  await openWorkspace(page, { failSave: true });
  await openSettings(page, "Workspace context");
  await pick(page, "Edit source: About you").click();
  const source = page.getByRole("textbox", { name: "Markdown source" });
  await source.fill("Keep this description draft.");
  await pick(page, "Back to Workspace context").click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(source).toHaveValue("Keep this description draft.");
  await page.evaluate(() => window.__filesTest.setFailure(false));
  await page
    .getByRole("dialog")
    .getByRole("button", { name: "Retry", exact: true })
    .click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  await pick(page, "Back to Workspace context").click();
  await expect(
    page.getByText("Keep this description draft.", { exact: true }),
  ).toBeVisible();
});
