import { chooseSelect } from "./select";
import { expect, test, type Page } from "./test";
import { t } from "@situate/localization";
import {
  nativeRequests,
  shellState,
  workspaceFixture,
} from "./workspace-fixture";
test.use({ localizationMode: "real" });
async function settings(page: Page) {
  const navigation = page.getByRole("button", {
    name: t("navigation.openNavigation"),
    exact: true,
  });
  await expect(page.locator(".chat-pane")).toBeVisible();
  if (await navigation.isVisible()) await navigation.click();
  await page
    .getByRole("button", { name: t("navigation.settings"), exact: true })
    .click();
  await page
    .getByRole("button", { name: t("settings.ai.title"), exact: true })
    .click();
}
test.describe("connection help on touch screens", () => {
  test.use({ hasTouch: true, isMobile: true });

  test("opens on tap without hover and dismisses on another tap", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 375, height: 850 });
    await workspaceFixture(page, shellState);
    await page.goto("/");
    expect(await page.evaluate(() => matchMedia("(hover: none)").matches)).toBe(
      true,
    );
    await settings(page);
    const help = page.getByRole("button", { name: t("ai.connections.info") });
    const panel = page.getByRole("dialog", { name: t("ai.connections.info") });
    await expect(panel).toBeHidden();
    await help.tap();
    await expect(panel).toBeVisible();
    await help.tap();
    await expect(panel).toBeHidden();
    await help.tap();
    await page.getByRole("heading", { name: t("ai.connections.title") }).tap();
    await expect(panel).toBeHidden();
  });
});

const configs = [
  {
    connectionId: "personal",
    label: "Personal",
    provider: "openai",
    endpoint: null,
  },
  { connectionId: "work", label: "Work", provider: "openai", endpoint: null },
];
for (const width of [375, 1280]) {
  test(
    `same-provider connection selection and confirmed device forgetting at ${width}px`,
    { tag: width < 600 ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual, browserName }) => {
      await page.setViewportSize({ width, height: 850 });
      await workspaceFixture(page, shellState, {
        aiConnections: configs,
        aiModel: "gpt-4.1",
      });
      await page.goto("/");
      const draft = page.getByRole("textbox", {
        name: t("navigation.message"),
        exact: true,
      });
      await draft.fill("Outline the weekend planting plan.");
      await settings(page);
      const connections = page.getByRole("region", {
        name: t("ai.connections.title"),
        exact: true,
      });
      const add = connections.getByRole("button", {
        name: t("ai.connections.add"),
        exact: true,
      });
      const help = connections.getByRole("button", {
        name: t("ai.connections.info"),
        exact: true,
      });
      const helpDialog = page.getByRole("dialog", {
        name: t("ai.connections.info"),
        exact: true,
      });
      const scope = page.getByText(
        "Connections stay on this device and don’t sync to other devices.",
        { exact: true },
      );
      await expect(add).toBeEnabled();
      await expect(add).toHaveClass(/situate-button--primary/);
      await expect(scope).toBeHidden();
      await expect(help).toHaveAttribute("aria-expanded", "false");
      await expect(help).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
      await visual.capture("ai.connections.overview");

      await help.press("Enter");
      await expect(helpDialog).toBeFocused();
      await expect(helpDialog).toHaveAccessibleDescription(
        "Connections stay on this device and don’t sync to other devices.",
      );
      await expect(help).toHaveAttribute("aria-expanded", "true");
      await expect(help).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
      await visual.capture("ai.connections.device-help");
      await page.keyboard.press("Escape");
      await expect(helpDialog).toBeHidden();
      await expect(help).toBeFocused();
      if (width === 1280) {
        await page.emulateMedia({ reducedMotion: "no-preference" });
        await help.hover();
        await expect(help).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
        await page.mouse.down();
        await expect(help).toHaveCSS("box-shadow", "none");
        await expect(help.locator("svg")).toHaveCSS("translate", "none");
        await expect(helpDialog).toBeHidden();
        await page.mouse.up();
        await page.emulateMedia({ reducedMotion: "reduce" });
      } else {
        await help.click();
      }
      await expect(helpDialog).toBeVisible();
      await help.click();
      await expect(helpDialog).toBeHidden();
      await help.click();
      await connections
        .getByRole("heading", { name: t("ai.connections.title"), exact: true })
        .click();
      await expect(helpDialog).toBeHidden();

      const work = page
        .locator(".connections li")
        .filter({ has: page.getByText("Work", { exact: true }) });
      await chooseSelect(page.locator("[id^=chat-connection--]"), "work");
      await expect(
        work.getByText(t("ai.connections.selected"), { exact: true }),
      ).toBeVisible();
      await chooseSelect(page.locator("[id^=chat-connection--]"), "personal");
      await page.locator(".advanced-settings summary").click();
      await expect(
        page.locator("[id^='settings-chat-model-']"),
      ).toHaveAttribute("data-value", "gpt-4.1");
      await visual.capture("ai.connections.selected");
      await work
        .getByRole("button", { name: t("ai.connections.rename"), exact: true })
        .click();
      const dialog = page.getByRole("dialog");
      const name = dialog.getByRole("textbox");
      await expect(name).toBeFocused();
      const cancel = dialog.getByRole("button", {
        name: t("navigation.cancel"),
        exact: true,
      });
      const rename = dialog.getByRole("button", {
        name: t("ai.connections.rename"),
        exact: true,
      });
      await expect(cancel).toHaveClass(/situate-button--secondary/);
      await expect(rename).toHaveClass(/situate-button--primary/);
      // WebKit follows the host's native keyboard-navigation preference.
      if (browserName === "chromium") {
        await page.keyboard.press("Tab");
        await expect(cancel).toBeFocused();
        await page.keyboard.press("Tab");
        await expect(rename).toBeFocused();
        await page.keyboard.press("Shift+Tab");
        await expect(cancel).toBeFocused();
        await page.keyboard.press("Shift+Tab");
        await expect(name).toBeFocused();
      }
      await name.fill("Personal");
      await dialog
        .getByRole("button", { name: t("ai.connections.rename"), exact: true })
        .click();
      await expect(dialog.getByRole("alert")).toBeVisible();
      await expect(name).toBeFocused();
      await expect(name).toHaveAttribute("aria-invalid", "true");
      await visual.capture("ai.connections.duplicate-name");
      await name.fill("Studio");
      await dialog
        .getByRole("button", { name: t("ai.connections.rename"), exact: true })
        .click();
      const studio = page
        .locator(".connections li")
        .filter({ has: page.getByText("Studio", { exact: true }) });
      await expect(studio).toBeVisible();
      await expect(page.locator("[id^=chat-connection--]")).toHaveAttribute(
        "data-value",
        "personal",
      );
      await studio
        .getByRole("button", { name: t("ai.connections.manage"), exact: true })
        .click();
      await expect(dialog).toBeVisible();
      await visual.capture("ai.connections.manage");
      await dialog
        .getByRole("button", { name: t("ai.connections.forget"), exact: true })
        .click();
      await expect(
        dialog.getByText(t("ai.connections.forgetEffect"), { exact: true }),
      ).toBeVisible();
      await expect(
        dialog.getByRole("button", {
          name: t("ai.connections.forget"),
          exact: true,
        }),
      ).toHaveClass(/situate-button--danger/);
      await visual.capture("ai.connections.forget-confirmation");
      await page.keyboard.press("Escape");
      await expect(
        studio.getByRole("button", {
          name: t("ai.connections.manage"),
          exact: true,
        }),
      ).toBeFocused();
      await studio
        .getByRole("button", { name: t("ai.connections.manage"), exact: true })
        .click();
      await dialog
        .getByRole("button", { name: t("ai.connections.forget"), exact: true })
        .click();
      await dialog
        .getByRole("button", { name: t("ai.connections.forget"), exact: true })
        .click();
      await expect(
        studio.getByText(t("native.ai.access.required"), { exact: true }),
      ).toBeVisible();
      await expect(page.locator(".connections li")).toHaveCount(2);
      await visual.capture("ai.connections.forgotten");
      await studio
        .getByRole("button", {
          name: t("ai.connections.disconnect"),
          exact: true,
        })
        .click();
      await expect(
        dialog.getByText(t("ai.connections.removeEffect"), { exact: true }),
      ).toBeVisible();
      await visual.capture("ai.connections.remove-confirmation");
      await dialog
        .getByRole("button", { name: t("ai.connections.remove"), exact: true })
        .click();
      await expect(page.locator(".connections li")).toHaveCount(1);
      expect(
        await page.evaluate(() =>
          Reflect.get(window, "__ipcCalls").filter(
            (call: { command: string }) =>
              call.command === "ai_rename_connection",
          ),
        ),
      ).toEqual([
        {
          command: "ai_rename_connection",
          args: { scope: "garden", connectionId: "work", label: "Studio" },
        },
      ]);
      expect(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth,
        ),
      ).toBe(true);
      const navigation = page.getByRole("button", {
        name: t("navigation.openNavigation"),
        exact: true,
      });
      if (await navigation.isVisible()) await navigation.click();
      await page.locator(".conversation-destination").first().click();
      await expect(draft).toHaveValue("Outline the weekend planting plan.");
    },
  );
}
for (const width of [375, 1280]) {
  test(
    `adding a second OpenAI account preserves the selected connection at ${width}px`,
    { tag: width < 600 ? "@visual-mobile" : "@visual-desktop" },
    async ({ page, visual }) => {
      await page.setViewportSize({ width, height: 850 });
      await workspaceFixture(page, shellState, {
        aiConnections: [configs[0]!],
        aiModel: "gpt-4.1",
      });
      await page.goto("/");
      await settings(page);
      await page
        .getByRole("button", { name: t("ai.connections.add"), exact: true })
        .click();
      await page
        .locator(".ai-provider-grid button")
        .filter({ has: page.getByText("OpenAI", { exact: true }) })
        .click();
      await page
        .getByLabel(t("ai.connections.label"), { exact: true })
        .fill("Studio");
      await page
        .locator(".ai-choices button")
        .filter({ has: page.getByText(t("ai.apiKeyMethod"), { exact: true }) })
        .click();
      await page.locator("input[id^=ai-key--]").fill("synthetic-second-key");
      await page
        .getByRole("button", { name: t("ai.saveAIAccess"), exact: true })
        .click();
      await expect(page.locator(".connections li")).toHaveCount(2);
      await expect(
        page.locator(".connections li").getByText("Studio", { exact: true }),
      ).toBeVisible();
      await expect(page.locator("[id^=chat-connection--]")).toHaveAttribute(
        "data-value",
        "personal",
      );
      await page.locator(".advanced-settings summary").click();
      await expect(
        page.locator("[id^='settings-chat-model-']"),
      ).toHaveAttribute("data-value", "gpt-4.1");
      await visual.capture("ai.connections.added-without-selecting");
      await chooseSelect(page.locator("[id^=chat-connection--]"), {
        label: "Studio",
      });
      await expect(
        page.locator("[id^='settings-chat-model-']"),
      ).toHaveAttribute("data-value", "recommended");
      await chooseSelect(page.locator("[id^=chat-connection--]"), "personal");
      await expect(
        page.locator("[id^='settings-chat-model-']"),
      ).toHaveAttribute("data-value", "gpt-4.1");
      const calls = await page.evaluate(
        () =>
          Reflect.get(window, "__ipcCalls") as {
            command: string;
            args: { config?: { label: string }; key?: string };
          }[],
      );
      expect(
        calls
          .filter((call) => call.command === "ai_save")
          .map((call) => call.args),
      ).toEqual([
        {
          scope: "garden",
          config: { provider: "openai", endpoint: null, label: "Studio" },
          key: "synthetic-second-key",
        },
      ]);
      expect(
        calls.filter((call) =>
          ["ai_begin", "ai_request"].includes(call.command),
        ),
      ).toEqual([]);
    },
  );
}

test(
  "custom endpoint optional key and destination-specific HTTP consent stay inside Settings",
  { tag: "@visual-mobile" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 375, height: 850 });
    await workspaceFixture(page, shellState, { aiConnections: [] });
    await page.goto("/");
    await settings(page);
    await page
      .getByRole("button", { name: t("ai.connections.add"), exact: true })
      .click();
    await page
      .getByRole("button", { name: t("ai.compatibleEndpoint") })
      .click();
    await page
      .getByLabel(t("ai.connections.label"), { exact: true })
      .fill("Local server");
    const endpoint = page.getByLabel(t("ai.openaiCompatibleEndpoint"), {
      exact: true,
    });
    await endpoint.fill("http://localhost:8888/v1");
    const consent = page.getByRole("checkbox", {
      name: t("ai.connections.httpConsent"),
      exact: true,
    });
    await expect(consent).not.toBeChecked();
    await visual.capture("ai.connections.http-warning");
    await consent.check();
    await endpoint.fill("http://localhost:9999/v1");
    await expect(consent).not.toBeChecked();
    await visual.capture("ai.connections.http-destination-changed");
    await consent.check();
    await page
      .getByRole("button", { name: t("ai.saveAIAccess"), exact: true })
      .click();
    await expect(
      page
        .locator(".connections li")
        .getByText("Local server", { exact: true }),
    ).toBeVisible();
    await expect(page.locator(".settings-content .ai-settings")).toBeVisible();
    await visual.capture("ai.connections.custom-model-required");
    const saves = await page.evaluate(() =>
      Reflect.get(window, "__ipcCalls").filter(
        (call: { command: string }) => call.command === "ai_save",
      ),
    );
    expect(saves).toHaveLength(1);
    expect(saves[0].args).toEqual({
      scope: "garden",
      config: {
        provider: "custom",
        endpoint: "http://localhost:9999/v1",
        label: "Local server",
        httpAcknowledgement: "http://localhost:9999/v1",
      },
      key: "",
    });
  },
);
test("the native login fixture preserves the cancellation error and does not save a connection", async ({
  page,
}) => {
  await workspaceFixture(page, shellState, {
    aiLoginOutcome: "pending",
    aiConnections: configs,
  });
  await page.goto("/");
  const results = await page.evaluate(async () => {
    const invoke = Reflect.get(window, "__TAURI_INTERNALS__").invoke;
    const scope = "garden";
    const before = await invoke("ai_connections", { scope });

    const id = await invoke("ai_openai_start", { scope });
    const browserResult = invoke("ai_openai_wait", { scope, id }).catch(
      (reason: unknown) => reason,
    );
    await invoke("ai_openai_cancel", { scope, id });

    return {
      browser: await browserResult,
      before,
      after: await invoke("ai_connections", { scope }),
    };
  });
  expect(results.browser).toBe("native.ai.login.cancelled");
  expect(results.after).toEqual(results.before);
});

async function addOpenAiConnection(page: Page) {
  const connections = page.getByRole("region", {
    name: "Connections",
    exact: true,
  });
  await connections.getByRole("button", { name: "Add connection" }).click();
  await page
    .locator(".ai-provider-grid")
    .getByRole("button", { name: "OpenAI", exact: true })
    .click();
  await page
    .locator(".ai-choices button")
    .filter({ has: page.getByText(t("ai.apiKeyMethod"), { exact: true }) })
    .click();
  await page.locator("input[id^=ai-key--]").fill("synthetic-test-key");
  await page
    .getByRole("button", { name: t("ai.saveAIAccess"), exact: true })
    .click();
  await expect(
    connections.getByText("Selected for this workspace", { exact: true }),
  ).toBeVisible();
}

test(
  "a new chat with no access welcomes the user and opens AI settings directly",
  { tag: "@visual-desktop" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 1280, height: 850 });
    await workspaceFixture(page, shellState, { aiConnections: [] });
    await page.goto("/");
    await page
      .getByRole("navigation", { name: "Workspace navigation" })
      .getByLabel("New chat", { exact: true })
      .click();
    const notice = page.getByRole("heading", {
      name: "Bend is all ears.",
      exact: true,
    });
    const openAiSettings = page.getByRole("button", {
      name: "Open AI settings",
    });
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    const send = page.getByRole("button", {
      name: "Send message",
      exact: true,
    });
    await expect(notice).toBeVisible();
    await expect(openAiSettings).toBeFocused();
    await expect(
      page.getByText(
        "To chat in this workspace, set up AI access on this device.",
        { exact: true },
      ),
    ).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(draft).toHaveCount(0);
    await expect(send).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: /^(Model|Attach file|Chat actions)$/u }),
    ).toHaveCount(0);
    await visual.capture("ai.connections.chat-unconfigured");
    expect(await nativeRequests(page)).toHaveLength(0);

    await openAiSettings.press("Enter");
    await expect(
      page.getByRole("heading", { name: "AI & models" }),
    ).toBeVisible();
    await addOpenAiConnection(page);
    await page
      .getByRole("button", { name: "Back in this pane", exact: true })
      .click();
    await expect(draft).toBeEditable();
    await expect(openAiSettings).toHaveCount(0);
    await draft.fill("Plan the garden path.");
    await expect(send).toBeEnabled();
    expect(await nativeRequests(page)).toHaveLength(0);
  },
);

test(
  "a new device offers ordinary local setup and retains the conversation draft",
  { tag: "@visual-mobile" },
  async ({ page, visual }) => {
    await page.setViewportSize({ width: 375, height: 850 });
    await workspaceFixture(page, shellState, {
      aiConnections: [],
      aiConversations: [
        {
          id: "legacy",
          title: "Garden layout",
          draft: "Keep the garden path accessible.",
          messages: [
            {
              role: "user",
              content: "Where should the garden path go?",
              timestamp: 1,
            },
          ],
        },
      ],
    });
    await page.goto("/");
    const draft = page.getByRole("textbox", {
      name: t("navigation.message"),
      exact: true,
    });
    const draftText = "Keep the garden path accessible.";
    const renderedDraft = page.getByText(draftText, { exact: true });
    await expect(
      page.getByText(t("chat.noConnection"), { exact: true }),
    ).toBeVisible();
    await expect(renderedDraft).toHaveCount(0);
    await expect(draft).toHaveCount(0);
    await expect(
      page.getByText("Where should the garden path go?", { exact: true }),
    ).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await visual.capture("ai.connections.chat-history-unconfigured");
    await expect(
      page.getByRole("button", {
        name: t("navigation.sendMessage"),
        exact: true,
      }),
    ).toHaveCount(0);
    await page.getByRole("button", { name: t("chat.openAiSettings") }).click();
    await expect(
      page.getByText(t("ai.connections.empty"), { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByRole("combobox", { name: "Default connection for chats" }),
    ).toBeDisabled();
    await expect(page.getByRole("alert")).toHaveCount(0);
    await visual.capture("ai.connections.new-device");
    await page
      .getByRole("button", { name: t("ai.connections.add"), exact: true })
      .click();
    await expect(
      page.getByRole("heading", { name: t("ai.chooseAProvider"), exact: true }),
    ).toBeVisible();
    await visual.capture("ai.connections.new-device-setup");
    await page
      .locator(".ai-embedded")
      .getByRole("button", { name: t("navigation.cancel"), exact: true })
      .click();
    await page.getByText(t("settings.ai.advanced"), { exact: true }).click();
    await expect(
      page.getByRole("combobox", { name: t("settings.ai.thinking") }),
    ).toBeDisabled();
    const smallModelHelp = page.getByRole("button", {
      name: "About Small Model",
    });
    await expect(
      page.getByText("For conversation titles and activity comments."),
    ).toBeHidden();
    await smallModelHelp.click();
    const help = page.getByRole("dialog", { name: "About Small Model" });
    await expect(help).toHaveAccessibleDescription(
      "For conversation titles and activity comments.",
    );
    await visual.capture("ai.connections.small-model-help");
    await page.keyboard.press("Escape");
    await expect(help).toBeHidden();
    await page
      .getByRole("button", { name: "Back in this pane", exact: true })
      .click();
    const openAiSettings = page.getByRole("button", {
      name: t("chat.openAiSettings"),
    });
    await expect(openAiSettings).toBeVisible();
    await expect(renderedDraft).toHaveCount(0);
    await expect(draft).toHaveCount(0);
    await openAiSettings.click();
    await addOpenAiConnection(page);
    await page
      .getByRole("button", { name: "Back in this pane", exact: true })
      .click();
    await expect(draft).toHaveValue(draftText);
    expect(await nativeRequests(page)).toEqual([]);
    expect(
      await page.evaluate(() =>
        Reflect.get(window, "__ipcCalls").filter((call: { command: string }) =>
          ["ai_associate_connections", "ai_begin", "ai_request"].includes(
            call.command,
          ),
        ),
      ),
    ).toEqual([]);
  },
);
