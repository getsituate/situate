import { readFileSync } from "node:fs";
import type { PluginSource } from "../../src/plugins/types";
import { emptyLayout, reduceLayout } from "../../src/layout/model";
import { expect, test, type Page } from "./test";
import { addOpenAiConnection } from "./ai-connection";
import {
  nativeRequests,
  shellState,
  workspaceFixture,
  type NativeConversationFixture,
} from "./workspace-fixture";

function sourceFile(directory: string, file: string) {
  return readFileSync(
    new URL(`../../${directory}/${file}`, import.meta.url),
    "utf8",
  );
}
const gmailFiles = Object.fromEntries(
  ["plugin.json", "service.js", "ui.js"].map((file) => [
    file,
    sourceFile("src-tauri/plugins/gmail", file),
  ]),
);
const gmail: PluginSource = {
  manifest: JSON.parse(gmailFiles["plugin.json"]!),
  serviceEntry: gmailFiles["service.js"]!,
  uiEntry: gmailFiles["ui.js"]!,
  skills: [],
  modules: {},
};
const googleDirectory = "src-tauri/plugins/google";
const google: PluginSource = {
  manifest: JSON.parse(sourceFile(googleDirectory, "plugin.json")),
  serviceEntry: sourceFile(googleDirectory, "service.js"),
  uiEntry: sourceFile(googleDirectory, "ui.js"),
  skills: [],
  modules: {},
};
const example = "src/plugins/examples/gmail-inbox";
const consumer: PluginSource = {
  manifest: JSON.parse(sourceFile(example, "plugin.json")),
  serviceEntry: null,
  uiEntry: sourceFile(example, "ui.js"),
  skills: [],
  modules: {
    "account-settings.js": sourceFile(example, "account-settings.js"),
  },
};
const account = {
  id: "81000000-0000-4000-8000-000000000001",
  email: "mail@example.test",
  permissions: ["metadata"],
  missing: ["send"],
  partial: true,
  reconnect: false,
};

const installed = ({ manifest }: PluginSource) => ({
  id: manifest.id,
  manifest,
  enabled: true,
  error: null,
});

test.use({ localizationMode: "real", locale: "en-US" });

async function openSettings(page: Page) {
  const settings = page
    .getByRole("navigation", { name: "Workspace navigation" })
    .getByRole("button", { name: "Settings", exact: true });
  const navigation = page.getByRole("button", {
    name: "Open navigation",
    exact: true,
  });
  await expect(settings.or(navigation).first()).toBeVisible();
  if (!(await settings.isVisible())) await navigation.click();
  await settings.click();
}

async function openExperimental(page: Page) {
  await openSettings(page);
  await page.getByRole("button", { name: "Experimental features" }).click();
}

async function enableGoogle(page: Page) {
  await page.getByRole("switch", { name: "Google", exact: true }).click();
  await page
    .getByRole("button", { name: "Enable Google", exact: true })
    .click();
}

async function openPlugins(page: Page) {
  await page.locator('[data-action="manage-plugins"]').click();
  await expect(
    page.getByRole("heading", { name: "Plugins", exact: true }),
  ).toBeVisible();
}

test("opens the installed Gmail plugin settings in the originating pane", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  let sequence = 0;
  const nextId = () => `gmail-layout-${++sequence}`;
  const management = reduceLayout(
    emptyLayout(),
    { type: "open", target: { kind: "view", viewId: "plugins" } },
    nextId,
  );
  const tab = management.tabs[0]!;
  const layout = reduceLayout(
    management,
    { type: "split", tabId: tab.id, paneId: tab.activePaneId, edge: "right" },
    nextId,
  );
  await workspaceFixture(page, shellState, {
    installedPlugins: [installed(gmail)],
    pluginSources: { [gmail.manifest.id]: gmail },
    layout: {
      records: {
        garden: {
          revision: "gmail-layout",
          data: { version: 1, layout, pinnedViews: [] },
        },
      },
    },
  });
  await page.goto("/");
  const card = page.getByRole("article", { name: "Gmail", exact: true });
  await expect(card).toBeVisible();
  await expect(card.getByText("Gmail on this device")).toBeVisible();
  await expect(
    page.getByRole("switch", { name: "Gmail", exact: true }),
  ).toHaveCount(0);
  const panes = page.locator(".pane-tile");
  await expect(panes.last()).toHaveAttribute("aria-label", "Pane: New tab");
  await card
    .getByRole("button", { name: "Settings", exact: true })
    .dispatchEvent("click");
  await expect(
    panes.first().getByRole("heading", { name: "Connected accounts" }),
  ).toBeVisible();
  await expect(panes.last()).toHaveAttribute("aria-label", "Pane: New tab");
  const settingsPane = panes.first();
  await settingsPane.getByRole("button", { name: "Connect account" }).click();
  const reading = settingsPane.getByRole("group", {
    name: "Reading",
    exact: true,
  });
  const writing = settingsPane.getByRole("group", {
    name: "Drafts and sending",
    exact: true,
  });
  await expect(reading).toBeVisible();
  await page.setViewportSize({ width: 1100, height: 900 });
  await expect
    .poll(async () => {
      const [first, second] = await Promise.all([
        reading.boundingBox(),
        writing.boundingBox(),
      ]);
      return !!first && !!second && second.x === first.x && second.y > first.y;
    })
    .toBe(true);
  await panes
    .first()
    .getByRole("button", { name: "Back in this pane" })
    .click();
  await expect(card).toBeVisible();
});

test(
  "offers a Gmail migration after enabling Google and starts one development chat on request",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const dependent = installed(consumer);
    const disabled = {
      ...dependent,
      id: "weekly-mail",
      enabled: false,
      manifest: {
        ...dependent.manifest,
        id: "weekly-mail",
        name: "Weekly mail",
      },
    };
    const unrelated = {
      ...dependent,
      id: "unrelated-tool",
      manifest: {
        ...dependent.manifest,
        id: "unrelated-tool",
        name: "Unrelated tool",
        dependencies: [],
      },
    };
    await workspaceFixture(page, shellState, {
      installedPlugins: [
        { ...installed(gmail), enabled: false },
        dependent,
        disabled,
        unrelated,
      ],
      pluginSources: {
        [gmail.manifest.id]: gmail,
        [google.manifest.id]: google,
        [consumer.manifest.id]: consumer,
      },
      aiConnection: { provider: "openai", endpoint: null },
      aiModel: "gpt-5.4",
    });
    await page.goto("/");
    await openExperimental(page);
    const proposal = page.getByRole("heading", {
      name: "Switch from Gmail to Google",
    });
    const start = page.getByRole("button", {
      name: "Switch plugins to Google in chat",
    });
    await expect(proposal).toHaveCount(0);
    await enableGoogle(page);
    await expect(proposal).toBeVisible();
    await expect(
      page.getByText(/Install Google and connect your Gmail account/),
    ).toBeVisible();
    await expect(start).toHaveCount(0);
    await visual.capture("google.migration-setup");
    await page
      .getByRole("button", { name: "Install Google in this workspace" })
      .click();
    await expect(start).toBeVisible();
    await visual.capture("google.migration-offer");
    expect(await nativeRequests(page)).toHaveLength(0);
    await page.evaluate(() => {
      const native = Reflect.get(window, "__TAURI_INTERNALS__") as {
        invoke(command: string, args: unknown): Promise<unknown>;
      };
      const invoke = native.invoke;
      const statusGate = new Promise<void>((resolve) => {
        Reflect.set(window, "__releaseMigrationStatus", resolve);
      });
      native.invoke = async (command, args) => {
        if (command === "ai_preview_conversation_status") {
          Reflect.set(window, "__migrationStatusRequested", true);
          await statusGate;
        }
        return invoke(command, args);
      };
    });
    await start.click();
    await page.waitForFunction(() =>
      Reflect.get(window, "__migrationStatusRequested"),
    );
    await expect(start).toBeVisible();
    await page.evaluate(() =>
      Reflect.get(window, "__releaseMigrationStatus")(),
    );

    await expect.poll(async () => (await nativeRequests(page)).length).toBe(1);
    const [request] = await nativeRequests(page);
    const record = await page.evaluate(
      ({ scope, conversation }) =>
        (
          Reflect.get(
            window,
            "__nativeConversationFixture",
          ) as NativeConversationFixture
        ).getRecord(scope, conversation),
      request!,
    );
    expect(record.development).toEqual({ version: 2 });
    const assignment = record.messages.find(
      (message) => message.role === "user",
    )?.content;
    expect(assignment).toContain(
      "(`situate-google`): gmail-inbox, weekly-mail.",
    );
    expect(assignment).not.toContain("unrelated-tool");
    expect(assignment).toContain(
      "Leave both connections, their Google accounts, and their permissions unchanged.",
    );
    await expect(
      page.getByText(
        /Move these plugins in this workspace from the Gmail connection/,
      ),
    ).toBeVisible();
  },
);

test("keeps the Gmail migration as a draft when no AI model is available", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await workspaceFixture(page, shellState, {
    aiConnections: [],
    installedPlugins: [
      installed(gmail),
      installed(google),
      installed(consumer),
    ],
    pluginSources: {
      [gmail.manifest.id]: gmail,
      [google.manifest.id]: google,
      [consumer.manifest.id]: consumer,
    },
  });
  await page.addInitScript(() =>
    localStorage.setItem("google-experiment-fixture", "true"),
  );
  await page.goto("/");
  await openExperimental(page);
  await page
    .getByRole("button", { name: "Switch plugins to Google in chat" })
    .click();
  const chat = page.getByRole("region", { name: "Conversation", exact: true });
  const draft = chat.getByRole("textbox", { name: "Message", exact: true });
  const settings = chat.getByRole("button", {
    name: "Open AI settings",
    exact: true,
  });
  await expect(settings).toBeVisible();
  await expect(draft).toHaveCount(0);
  expect(await nativeRequests(page)).toHaveLength(0);

  await settings.click();
  await addOpenAiConnection(page);
  await page.getByRole("button", { name: "Back in this pane" }).click();
  await expect(draft).toHaveValue(/\(`situate-google`\): gmail-inbox\./);
  expect(await nativeRequests(page)).toHaveLength(0);
});

test("does not suggest a Gmail migration if Gmail is not installed", async ({
  page,
}) => {
  await workspaceFixture(page, shellState, {
    installedPlugins: [installed(consumer)],
    pluginSources: {
      [consumer.manifest.id]: consumer,
      [google.manifest.id]: google,
    },
  });
  await page.goto("/");
  await openExperimental(page);
  await enableGoogle(page);
  await expect(
    page.getByRole("button", { name: "Install Google in this workspace" }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "Install Google in this workspace" })
    .click();
  await expect(page.getByText(/Google is installed/)).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "Switch from Gmail to Google" }),
  ).toHaveCount(0);
  expect(await nativeRequests(page)).toHaveLength(0);
});

test("offers a settings update instead of reinstalling the existing connection", async ({
  page,
}) => {
  await workspaceFixture(page, shellState, {
    installedPlugins: [installed(gmail)],
    pluginSources: { [gmail.manifest.id]: gmail },
    gmailUpdateAvailable: true,
  });
  await page.addInitScript(() =>
    localStorage.setItem("gmail-experiment-fixture", "true"),
  );
  await page.goto("/");
  await openSettings(page);
  await page.getByRole("button", { name: "Experimental features" }).click();
  await expect(
    page.getByRole("switch", { name: "Gmail", exact: true }),
  ).toHaveCount(0);
  await openPlugins(page);
  await page.getByText("Gmail on this device", { exact: true }).click();
  const update = page.getByRole("button", { name: "Update Gmail settings" });
  await expect(update).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Activate Gmail on this device" }),
  ).toHaveCount(0);
  await update.click();
  await expect(update).toHaveCount(0);
  await expect(
    page.getByText(/Gmail is active for this workspace/),
  ).toBeVisible();
});

test(
  "updates a previous Google settings view without replacing the connected account",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await workspaceFixture(page, shellState, {
      installedPlugins: [installed(google)],
      pluginSources: { [google.manifest.id]: google },
      googleAccounts: [account],
      googleUpdateAvailable: true,
    });
    await page.addInitScript(() =>
      localStorage.setItem("google-experiment-fixture", "true"),
    );
    await page.goto("/");
    const openGoogle = async () => {
      await page
        .getByRole("navigation", { name: "Workspace navigation" })
        .getByRole("button", { name: "Plugins", exact: true })
        .click();
      await page
        .getByRole("article", { name: "Google", exact: true })
        .getByRole("button", { name: "Settings" })
        .click();
    };
    await openGoogle();
    const error = page.getByRole("dialog", {
      name: "Action could not be completed",
    });
    await expect(error).toContainText(
      "Update Google settings under Settings → Experimental features",
    );
    await error.getByRole("button", { name: "Dismiss" }).click();

    await openSettings(page);
    await page.getByRole("button", { name: "Experimental features" }).click();
    const update = page.getByRole("button", { name: "Update Google settings" });
    await update.click();
    const notice = page.getByRole("dialog", {
      name: "Update Google settings?",
    });
    await expect(notice).toContainText(
      "Your connected accounts and permissions stay the same.",
    );
    await visual.capture("google.settings-update");
    await notice.getByRole("button", { name: "Cancel" }).click();
    await expect(update).toBeFocused();
    await update.click();
    await notice
      .getByRole("button", { name: "Update Google settings" })
      .click();
    await expect(update).toHaveCount(0);
    await expect(page.getByText(/Google is installed/)).toBeVisible();

    await openGoogle();
    const connected = page.getByRole("article", { name: account.email });
    await expect(connected).toBeVisible();
    await expect(
      connected.getByRole("region", { name: "Gmail", exact: true }),
    ).toContainText("Read message details");
    await expect(error).toHaveCount(0);
  },
);

test(
  "installs Google alongside Gmail and connects with Calendar-only permissions",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await workspaceFixture(page, shellState, {
      installedPlugins: [installed(gmail)],
      pluginSources: {
        [gmail.manifest.id]: gmail,
        [google.manifest.id]: google,
      },
      googleGrant: {
        ...account,
        permissions: ["calendarOwnAvailability", "read", "metadata"],
        missing: [],
        partial: false,
      },
    });
    await page.goto("/");
    await openSettings(page);
    await page.getByRole("button", { name: "Experimental features" }).click();
    await page.getByRole("switch", { name: "Google", exact: true }).click();
    await page.getByRole("button", { name: "Enable Google" }).click();
    await page
      .getByRole("button", { name: "Install Google in this workspace" })
      .click();
    await expect(page.getByText(/Google is installed/)).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "Switch from Gmail to Google" }),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Switch plugins to Google in chat" }),
    ).toHaveCount(0);
    await openPlugins(page);
    await expect(
      page.getByRole("article", { name: "Gmail", exact: true }),
    ).toBeVisible();
    await page
      .getByRole("article", { name: "Google", exact: true })
      .getByRole("button", { name: "Settings" })
      .click();
    const connect = page.getByRole("button", { name: "Connect account" });
    await expect(page.getByText("No Google accounts connected.")).toBeVisible();
    await visual.capture("google.no-accounts");
    await connect.click();
    await expect(page.getByRole("checkbox")).toHaveCount(5);
    await expect(
      page.getByRole("checkbox", { name: "Read and search email" }),
    ).not.toBeChecked();
    await expect(
      page.getByRole("checkbox", { name: "Read message details" }),
    ).toHaveCount(0);
    await page
      .getByRole("checkbox", { name: "Check your availability" })
      .check();
    const create = page.getByRole("checkbox", {
      name: "Create events on calendars you own",
    });
    await create.check();
    await expect(create).toBeChecked();
    await expect(
      page.getByRole("button", { name: "Continue to Google" }),
    ).toBeInViewport();
    await visual.capture("google.permissions");
    const info = page.getByRole("button", { name: "About Google permissions" });
    const explanation = page.getByRole("dialog", {
      name: "About Google permissions",
    });
    await expect(
      page.getByText("Google may show broader access.", { exact: false }),
    ).not.toBeVisible();
    await info.press("Enter");
    await expect(explanation).toBeVisible();
    await expect(explanation).toContainText(
      "Plugins can use only the actions you select and Google grants.",
    );
    await visual.capture("google.permission-info");
    await page.keyboard.press("Escape");
    await expect(explanation).not.toBeVisible();
    await expect(info).toBeFocused();
    await page
      .getByRole("button", { name: "More Google Calendar permissions" })
      .click();
    await expect(
      page.getByRole("checkbox", { name: "Read calendar sharing rules" }),
    ).toBeVisible();
    await visual.capture("google.individual-permissions");
    await page
      .getByRole("button", { name: "Fewer Google Calendar permissions" })
      .click();
    await expect(create).toBeChecked();
    await page.getByRole("button", { name: "Continue to Google" }).click();
    const identity = page.getByRole("heading", { name: account.email });
    await expect(identity).toBeFocused();
    await expect(
      page.getByRole("region", { name: "Gmail", exact: true }),
    ).toContainText("No access");
    const calendar = page.getByRole("region", {
      name: "Google Calendar",
      exact: true,
    });
    await expect(calendar).toContainText("Check your availability");
    await expect(calendar.getByRole("status")).toContainText(
      "Not granted: Create events on calendars you own",
    );
    await visual.capture("google.partial-grant");

    const edit = (service: string) =>
      page.getByRole("button", {
        name: `Edit permissions for ${service}: ${account.email}`,
      });
    await edit("Gmail").click();
    await expect(
      page.getByRole("heading", { name: "Edit Gmail permissions" }),
    ).toBeFocused();
    await expect(
      page.getByRole("region", { name: "Google Calendar", exact: true }),
    ).toHaveCount(0);
    await page.getByRole("checkbox", { name: "Read and search email" }).check();
    await expect(
      page.getByText("Still selected: Check your availability"),
    ).toBeVisible();
    await visual.capture("google.edit-service");

    const readingOptions = page.getByText("Adjust reading access", {
      exact: true,
    });
    const fullReading = page.getByRole("radio", {
      name: "Read and search email",
    });
    const detailsOnly = page.getByRole("radio", {
      name: "Read message details only",
    });
    await expect(fullReading).not.toBeVisible();
    await readingOptions.click();
    await expect(fullReading).toBeChecked();
    await detailsOnly.check();
    const limitedReading = page.getByRole("checkbox", {
      name: "Read message details only",
    });
    await expect(limitedReading).toBeChecked();
    await visual.capture("google.read-details-only");
    await readingOptions.click();
    await expect(detailsOnly).not.toBeVisible();
    await expect(limitedReading).toBeChecked();
    await limitedReading.uncheck();
    await page.getByRole("checkbox", { name: "Read and search email" }).check();
    await page.getByRole("button", { name: "Continue to Google" }).click();
    await expect(identity).toBeFocused();
    await expect(calendar).toContainText("Check your availability");
    await expect(calendar.getByRole("status")).toHaveCount(0);

    await edit("Google Calendar").click();
    await page
      .getByRole("checkbox", { name: "Check your availability" })
      .uncheck();
    const submit = page.getByRole("button", { name: "Continue to Google" });
    await submit.click();
    const revoke = page.getByRole("dialog", {
      name: "Revoke access and reconnect?",
    });
    await expect(revoke).toContainText("Check your availability");
    await visual.capture("google.revoke-permission");
    await page.keyboard.press("Escape");
    await expect(revoke).toHaveCount(0);
    await expect(submit).toBeFocused();
    await page.getByRole("button", { name: "Back to accounts" }).click();
    await expect(edit("Google Calendar")).toBeFocused();

    await page.setViewportSize({ width: 520, height: 900 });
    await connect.click();
    const mailTitle = page.getByRole("heading", { name: "Gmail", exact: true });
    const calendarTitle = page.getByRole("heading", {
      name: "Google Calendar",
      exact: true,
    });
    await expect
      .poll(async () => {
        const [mail, cal] = await Promise.all([
          mailTitle.boundingBox(),
          calendarTitle.boundingBox(),
        ]);
        return mail && cal && mail.x === cal.x && mail.y < cal.y;
      })
      .toBeTruthy();
    await expect(
      page.getByRole("button", { name: "Continue to Google" }),
    ).toBeInViewport();
    await visual.capture("google.permissions-narrow");

    await page.getByRole("button", { name: "Select all permissions" }).click();
    await expect(page.getByRole("checkbox")).toHaveCount(40);
    await expect(page.getByRole("checkbox", { checked: false })).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: "Continue to Google" }),
    ).toBeInViewport();
  },
);

for (const width of [700, 1440]) {
  test(
    `An installed Gmail connection remains usable by its consumer at ${width}px`,
    { tag: "@visual-desktop" },
    async ({ page, visual }) => {
      await page.setViewportSize({ width, height: 900 });
      await workspaceFixture(page, shellState, {
        gmailGrant: account,
        gmailNeedsActivation: true,
        installedPlugins: [installed(gmail), installed(consumer)],
        pluginSources: {
          [consumer.manifest.id]: consumer,
          [gmail.manifest.id]: gmail,
        },
        pluginSourceFiles: { [gmail.manifest.id]: gmailFiles },
      });
      await page.goto("/");
      const gmailCard = page.getByRole("article", {
        name: "Gmail",
        exact: true,
      });
      const inboxCard = page.getByRole("article", {
        name: "Gmail inbox",
        exact: true,
      });
      const settings = (card: typeof gmailCard) =>
        card.getByRole("button", { name: "Settings", exact: true });
      const back = () =>
        page.getByRole("button", { name: "Back in this pane" }).click();
      await openSettings(page);
      await openPlugins(page);
      await expect(gmailCard).toBeVisible();
      await expect(
        page.getByRole("switch", { name: "Gmail", exact: true }),
      ).toHaveCount(0);
      const deviceSettings = gmailCard.getByText("Gmail on this device", {
        exact: true,
      });
      await deviceSettings.click();
      await gmailCard
        .getByRole("switch", { name: "Gmail", exact: true })
        .click();
      await page
        .getByRole("dialog")
        .getByRole("button", { name: "Enable Gmail" })
        .click();
      await page
        .getByRole("button", { name: "Activate Gmail on this device" })
        .click();
      await expect(
        page.getByText(/Gmail is active for this workspace/),
      ).toBeVisible();
      await gmailCard.scrollIntoViewIfNeeded();
      await visual.capture("gmail.device-settings");
      await deviceSettings.click();
      await expect(
        gmailCard.getByRole("switch", { name: "Gmail", exact: true }),
      ).toHaveCount(0);
      await visual.capture("gmail.connection-card");
      await gmailCard
        .getByRole("button", { name: "View files", exact: true })
        .click();
      await expect(page.locator(".plugin-files-view h1")).toHaveText("Gmail");
      await expect(
        page.getByRole("button", { name: "service.js", exact: true }),
      ).toBeVisible();
      await page
        .getByRole("button", { name: "‹ Back to plugins", exact: true })
        .click();
      await settings(gmailCard).click();
      await expect(
        page.getByText("No Gmail accounts connected."),
      ).toBeVisible();
      await visual.capture("gmail.no-accounts");
      const connect = page.getByRole("button", { name: "Connect account" });
      await connect.press("Enter");
      await expect(
        page.getByRole("heading", { name: "Connect account" }),
      ).toBeFocused();
      await page
        .getByRole("button", { name: "Back to Gmail accounts" })
        .click();
      await expect(connect).toBeFocused();
      await connect.click();
      await page.getByRole("button", { name: "Continue to Google" }).click();
      await expect(
        page.getByRole("checkbox", { name: "Read message details" }),
      ).toBeFocused();
      await expect(page.getByRole("alert")).toHaveText(
        "Select at least one permission.",
      );
      await expect(
        page.getByRole("checkbox", { name: /Permanently delete/ }),
      ).not.toBeChecked();
      await page
        .getByRole("checkbox", { name: "Read message details" })
        .check();
      await page.getByRole("checkbox", { name: "Send email" }).check();
      await visual.capture("gmail.permissions");
      await page.getByRole("button", { name: "Continue to Google" }).click();
      await expect(
        page.getByRole("heading", { name: account.email }),
      ).toBeVisible();
      await expect(page.getByText("Not granted: Send email")).toBeVisible();
      await visual.capture("gmail.partial-grant");
      await back();
      await settings(inboxCard).click();
      const selector = page.getByLabel("Gmail account", { exact: true });
      await selector.selectOption({ label: account.email });
      await expect(selector).toHaveValue(account.id);
      await back();
      await settings(inboxCard).click();
      await expect(selector).toHaveValue(account.id);
      await back();
      await settings(gmailCard).click();
      await page
        .getByRole("button", {
          name: `Disconnect: ${account.email}`,
          exact: true,
        })
        .click();
      const confirm = page.getByRole("dialog", {
        name: "Disconnect Gmail account?",
      });
      await expect(confirm).toBeVisible();
      await visual.capture("gmail.disconnect-confirmation");
      await confirm
        .getByRole("button", { name: "Disconnect", exact: true })
        .click();
      await expect(
        page.getByText("No Gmail accounts connected."),
      ).toBeVisible();
      await back();
      await settings(inboxCard).click();
      await expect(selector).toBeEnabled();
      await expect(selector).toHaveValue("");
    },
  );
}
