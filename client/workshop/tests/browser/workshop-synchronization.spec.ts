import { selectOption } from "./select";
import { expect, test, type Locator, type Page } from "./test";

async function open(controls: Page, scenario: string, profile = "mac") {
  await controls.goto(
    `/?workshop=controls&scenario=${scenario}&profile=${profile}`,
  );
  const popup = controls.waitForEvent("popup");
  await controls
    .getByRole("button", { name: "Open preview", exact: true })
    .click();
  return popup;
}

const overview = (preview: Page) =>
  preview.getByRole("region", { name: "Synchronization status" });

async function expectSyncStatus(
  preview: Page,
  address: string,
  status = "Synchronization on",
) {
  await expect(
    overview(preview).getByRole("heading", { name: status, exact: true }),
  ).toBeVisible();
  await expect(
    overview(preview).getByText(address, { exact: true }),
  ).toBeVisible();
}

const syncIndicator = (surface: Page | Locator, status: string) =>
  surface.getByRole("button", {
    name: `Synchronization: ${status}`,
    exact: true,
  });

async function expectSyncIndicatorReady(preview: Page) {
  const sidebarVisible = await preview.evaluate(
    () => matchMedia("(min-width: 1184px)").matches,
  );
  if (!sidebarVisible)
    await preview
      .getByRole("button", { name: /^Workspace navigation:/ })
      .click();
  await expect(syncIndicator(preview, "Up to date")).toBeVisible();
  if (!sidebarVisible)
    await preview.getByRole("button", { name: "Close navigation" }).click();
}

const account = (preview: Page | Locator) =>
  preview.getByRole("combobox", { name: "Situate account" });
const applicationActions = (preview: Page) =>
  preview.getByRole("button", { name: "Application actions" });
const bring = (preview: Page) =>
  preview.getByRole("button", { name: /Bring a workspace from sync/ });

async function signIn(surface: Page | Locator, address: string) {
  await surface.getByLabel("Email address").fill(address);
  await surface.getByRole("button", { name: "Send code" }).click();
  await surface.getByLabel("Email code", { exact: true }).fill("123456");
  await surface.getByRole("button", { name: "Verify code" }).click();
}

test("signed-out setup is scoped to the current workspace", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-signed-out");
  await preview.setViewportSize({ width: 1040, height: 700 });
  const status = overview(preview);
  await expect(
    status.getByRole("heading", { name: "Only on this device" }),
  ).toBeVisible();
  await expect(status.getByText("Field notes", { exact: true })).toHaveCount(0);
  await expect(
    status.getByText(/Your files and changes stay on this device/),
  ).toBeVisible();
  await expect(
    status.getByText(/could lose files you haven’t copied elsewhere/),
  ).toBeVisible();
  await expect(
    status.getByText(/Changes sync automatically with end-to-end encryption/),
  ).toBeVisible();
  await expect(status.getByText(/Not signed in/)).toHaveCount(0);
  await expect(
    preview.getByRole("combobox", { name: "Workspace", exact: true }),
  ).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("workspace-signed-out.png"),
  });
  const trigger = status.getByRole("button", {
    name: "Set up synchronization",
  });
  await trigger.focus();
  await preview.keyboard.press("Enter");
  const dialog = preview.getByRole("dialog");
  await expect(dialog).toHaveAccessibleName("Sign in to Situate");
  await expect(dialog).toHaveAccessibleDescription("");
  await expect(dialog.getByText("Field notes", { exact: true })).toHaveCount(0);
  await expect(dialog.getByLabel("Email address")).toBeFocused();
  await preview.screenshot({ path: info.outputPath("setup-sign-in.png") });
  await dialog.getByLabel("Email address").fill("private@example.com");
  await dialog.getByLabel("Email address").press("Enter");
  await expect(dialog).toHaveAccessibleName("Check your email");
  await dialog.getByLabel("Email code", { exact: true }).fill("000000");
  await dialog.getByRole("button", { name: "Verify code" }).click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "Check the code and try again.",
  );
  await dialog.getByLabel("Email code", { exact: true }).fill("123456");
  await dialog.getByRole("button", { name: "Verify code" }).click();
  await expect(dialog).toHaveAccessibleName("Choose an account");
  await expect(dialog.getByRole("heading")).toBeFocused();
  await expect(dialog.getByText("Field notes", { exact: true })).toHaveCount(0);
  await expect(account(dialog)).toHaveText("private@example.com");
  await preview.screenshot({ path: info.outputPath("setup-account.png") });
  await dialog.getByRole("button", { name: "Continue" }).click();
  await expect(dialog).toHaveAccessibleName("Save a recovery key");
  await expect(dialog.getByText("Field notes", { exact: true })).toHaveCount(0);
  await dialog.getByRole("button", { name: "Back" }).click();
  await expect(account(dialog)).toHaveText("private@example.com");
  await preview.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(trigger).toBeFocused();
  await expect(
    status.getByRole("heading", { name: "Only on this device", exact: true }),
  ).toBeVisible();
});

test("an existing sign-in opens account selection but leaves synchronization off", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-signed-in");
  await preview.setViewportSize({ width: 1280, height: 780 });
  const status = overview(preview);
  await expect(
    status.getByRole("heading", { name: "Only on this device", exact: true }),
  ).toBeVisible();
  await expect(
    status.getByText("private@example.com", { exact: true }),
  ).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("local-workspace-signed-in.png"),
  });

  const reconnect = status.getByRole("button", { name: "Reconnect this copy" });
  await reconnect.hover();
  await preview.screenshot({ path: info.outputPath("reconnect-hover.png") });
  await reconnect.press("Enter");
  const dialog = preview.getByRole("dialog", { name: "Choose an account" });
  await expect(account(dialog)).toHaveText("private@example.com");
  await preview.keyboard.press("Escape");
  await expect(reconnect).toBeFocused();

  await status.getByRole("button", { name: "Set up synchronization" }).click();
  await expect(account(dialog)).toHaveText("private@example.com");
  await expect(
    dialog.getByRole("button", { name: "Add another account" }),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Continue" }).click();
  await expect(
    preview.getByRole("dialog", { name: "Save a recovery key" }),
  ).toBeVisible();
  await preview.keyboard.press("Escape");
  await expect(
    status.getByRole("heading", { name: "Only on this device" }),
  ).toBeVisible();
});

test("setup can add or select another account without changing the workspace", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-signed-out", "windows");
  await preview.setViewportSize({ width: 640, height: 480 });
  const reconnect = overview(preview).getByRole("button", {
    name: "Reconnect this copy",
  });
  await reconnect.focus();
  await expect(reconnect).toBeFocused();
  await expect(reconnect).toBeInViewport({ ratio: 0.98 });
  await preview.screenshot({
    path: info.outputPath("workspace-signed-out-narrow.png"),
  });
  const trigger = preview.getByRole("button", {
    name: "Set up synchronization",
  });
  await trigger.click();
  const dialog = preview.getByRole("dialog", {
    name: /Sign in to Situate|Check your email|Choose an account|Save a recovery key/,
  });
  await dialog.getByLabel("Email address").fill("private@example.com");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(trigger).toBeFocused();
  await trigger.click();
  await expect(dialog.getByLabel("Email address")).toHaveValue("");
  await signIn(dialog, "private@example.com");
  await dialog.getByRole("button", { name: "Add another account" }).click();
  await expect(dialog).toHaveAccessibleName("Sign in to Situate");
  await dialog.getByRole("button", { name: "Back" }).click();
  await expect(account(dialog)).toHaveText("private@example.com");
  await dialog.getByRole("button", { name: "Add another account" }).click();
  await signIn(dialog, "work@example.com");
  await expect(account(dialog)).toHaveText("work@example.com");
  await selectOption(account(dialog), "private@example.com");
  await expect(account(dialog)).toHaveText("private@example.com");
  await dialog.getByRole("button", { name: "Close setup" }).click();
  await expect(trigger).toBeFocused();
  await trigger.click();
  await expect(account(dialog)).toHaveText("Choose an account");
  await preview.screenshot({
    path: info.outputPath("setup-account-narrow.png"),
  });
  await dialog.getByRole("button", { name: "Continue" }).click();
  await expect(account(dialog)).toBeFocused();
  await selectOption(account(dialog), "work@example.com");
  await dialog.getByRole("button", { name: "Continue" }).click();
  await expect(dialog).toHaveAccessibleName("Save a recovery key");
  await expect(
    dialog.getByText("work@example.com", { exact: true }),
  ).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("setup-recovery-key-narrow.png"),
  });
  const start = dialog.getByRole("button", { name: "Start synchronization" });
  await start.scrollIntoViewIfNeeded();
  await expect(start).toBeInViewport({ ratio: 1 });
});

test("two open workspaces retain separate accounts and device lists", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1280, height: 800 });
  await expectSyncStatus(preview, "private@example.com");
  await expect(preview.getByText("Home Mac", { exact: true })).toBeVisible();
  await expect(preview.getByText("Office laptop", { exact: true })).toHaveCount(
    0,
  );
  await preview
    .getByRole("button", { name: "Workspace menu", exact: true })
    .click();
  await preview.getByRole("menuitem", { name: /Reading room/ }).click();
  const category = preview
    .getByRole("navigation", { name: "Settings categories" })
    .getByRole("button", { name: "Synchronization" });
  if (!(await category.isVisible()))
    await preview
      .getByRole("button", { name: "Settings", exact: true })
      .click();
  await category.click();
  await expectSyncStatus(preview, "work@example.com");
  await expect(
    preview.getByText("Office laptop", { exact: true }),
  ).toBeVisible();
  await expect(preview.getByText("Home Mac", { exact: true })).toHaveCount(0);
  await preview.screenshot({ path: info.outputPath("work-settings.png") });
});

test("bringing a workspace prompts for sign-in and can add a second account", async ({
  page,
}) => {
  const preview = await open(page, "sync-no-open-workspace", "windows");
  await preview.setViewportSize({ width: 750, height: 680 });
  await bring(preview).click();
  await expect(
    preview.getByText("Synced workspaces", { exact: true }),
  ).toHaveCount(0);
  await signIn(preview, "private@example.com");
  await expect(account(preview)).toHaveText("private@example.com");
  await expect(
    preview.getByRole("button", { name: "Open Field notes" }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Add another account" }).click();
  await signIn(preview, "work@example.com");
  await expect(account(preview)).toHaveText("work@example.com");
  await expect(
    preview.getByRole("button", { name: "Open Field notes" }),
  ).toHaveCount(0);
  await expect(
    preview.getByRole("button", { name: "Open Reading room" }),
  ).toBeVisible();
  await selectOption(account(preview), "private@example.com");
  await preview.getByRole("button", { name: "Open Field notes" }).click();
  await expect(
    preview.getByRole("heading", { name: "Unlock this workspace" }),
  ).toBeVisible();
});

test("account selection scopes device management without opening a workspace", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await preview.setViewportSize({ width: 550, height: 600 });
  await applicationActions(preview).focus();
  await preview.keyboard.press("ArrowDown");
  await expect(
    preview.getByRole("menuitem", { name: "Synchronization" }),
  ).toBeFocused();
  await preview.keyboard.press("Enter");
  await expect(account(preview)).toHaveText("Choose an account");
  await expect(
    preview.getByText("Synced workspaces", { exact: true }),
  ).toHaveCount(0);
  await selectOption(account(preview), "work@example.com");
  await expect(
    preview.getByRole("button", { name: "View devices for Field notes" }),
  ).toHaveCount(0);
  await preview.screenshot({ path: info.outputPath("account-workspaces.png") });
  await preview
    .getByRole("button", { name: "View devices for Reading room" })
    .click();
  await expect(
    preview.getByText("Office laptop", { exact: true }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Back to workspaces" }).click();
  await expect(applicationActions(preview)).toBeFocused();
});

test("first sync continues on a second device after code comparison", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-signed-out");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await preview.getByRole("button", { name: "Set up synchronization" }).click();
  const setup = preview.getByRole("dialog");
  await signIn(setup, "new@example.com");
  await expect(setup).toHaveAccessibleName("Create a Situate account");
  await setup.getByRole("button", { name: "Create account" }).click();
  await setup.getByRole("button", { name: "Continue" }).click();
  await expect(setup).toHaveAccessibleName("Save a recovery key");
  await expect(
    setup.getByText(
      /All data synced for this workspace is end-to-end encrypted/,
    ),
  ).toBeVisible();
  await expect(
    setup.getByText(/you’ll need this key to recover the synced copy/),
  ).toBeVisible();
  await expect(
    setup.getByText(
      /separate from the workspace\. Situate won’t show it again/,
    ),
  ).toBeVisible();
  await expect(setup.getByText(/the previous key won’t work/)).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("first-sync-recovery-key.png"),
  });
  await setup
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await setup.getByRole("button", { name: "Start synchronization" }).click();
  await expectSyncStatus(preview, "new@example.com", "Synchronizing…");
  await expectSyncStatus(preview, "new@example.com");
  await page.getByRole("button", { name: "Start on another device" }).click();
  await bring(preview).click();
  await signIn(preview, "new@example.com");
  await preview.getByRole("button", { name: "Open Field notes" }).click();
  await preview
    .getByRole("button", { name: "Approve on another device" })
    .click();
  await expect(
    preview.getByRole("heading", { name: "Waiting for approval" }),
  ).toBeVisible();
  const code = await preview
    .locator(".pairing-code")
    .filter({ visible: true })
    .textContent();
  await page.getByRole("button", { name: "View approval device" }).click();
  const approval = preview.getByRole("dialog", {
    name: "Approve device access",
  });
  await expect(approval).toBeVisible();
  expect(await approval.evaluate((dialog) => dialog.matches(":modal"))).toBe(
    true,
  );
  await expect(approval.getByRole("heading")).toBeFocused();
  await preview.keyboard.press("Enter");
  await expect(approval).toBeVisible();
  await expect(approval).toHaveAccessibleDescription(
    "Studio laptop is asking to open Field notes.",
  );
  await expect(approval.locator(".pairing-code")).toHaveText(code!);
  await preview.screenshot({ path: info.outputPath("approve-new-device.png") });
  await approval.getByRole("button", { name: "Codes match — approve" }).click();
  await expect(
    preview.getByText("Access granted to Studio laptop", { exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "View requesting device" }).click();
  await expect(
    preview.getByText("/Example/Workspaces/Field notes", { exact: true }),
  ).toBeVisible();
  const folder = preview.getByRole("button", { name: /^Save in/ });
  await expect(folder).toContainText("/Example/Workspaces");
  await folder.press("Enter");
  await expect(folder).toBeFocused();
  await expect(folder).toContainText("/Example/Selected folder");
  await expect(
    preview.getByRole("status", { name: "New workspace folder" }),
  ).toHaveText("/Example/Selected folder/Field notes");
  await preview.screenshot({ path: info.outputPath("download-location.png") });
  await preview.getByRole("button", { name: "Download and open" }).click();
  await expect(
    preview.getByRole("progressbar", { name: "Downloading workspace" }),
  ).toBeVisible();
  await expect(
    preview.getByText("/Example/Selected folder/Field notes", { exact: true }),
  ).toBeVisible();
  await expectSyncIndicatorReady(preview);
  await expect(
    preview.getByRole("heading", { name: "Bring a workspace from sync" }),
  ).toHaveCount(0);
});

test("expired, mismatched and declined requests leave the workspace locked", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await preview.setViewportSize({ width: 640, height: 480 });
  await bring(preview).click();
  await selectOption(account(preview), "private@example.com");
  await preview.getByRole("button", { name: "Open Garden journal" }).click();
  const request = preview.getByRole("button", {
    name: "Approve on another device",
  });
  await request.click();
  const deviceCode = preview.locator(".pairing-code").filter({ visible: true });
  const firstCode = await deviceCode.textContent();
  await page.getByRole("button", { name: "Expire request" }).click();
  await preview
    .getByRole("dialog", { name: "Device request expired" })
    .getByRole("button", { name: "Dismiss" })
    .click();
  await expect(request).toBeFocused();
  await request.click();
  await expect(deviceCode).not.toHaveText(firstCode!);
  const nextCode = await deviceCode.textContent();
  await page.getByRole("button", { name: "Show different code" }).click();
  await page.getByRole("button", { name: "View approval device" }).click();
  const approval = preview.getByRole("dialog", {
    name: "Approve device access",
  });
  await expect(approval).toBeInViewport({ ratio: 1 });
  await preview.screenshot({
    path: info.outputPath("approve-device-narrow.png"),
  });
  await expect(approval.locator(".pairing-code")).not.toHaveText(nextCode!);
  await approval.getByRole("button", { name: "Codes match — approve" }).click();
  await expect(
    preview.getByText("Access not granted to Studio laptop", { exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "View requesting device" }).click();
  await preview
    .getByRole("dialog", { name: "Device codes don’t match" })
    .getByRole("button", { name: "Dismiss" })
    .click();
  await request.click();
  await page.getByRole("button", { name: "View approval device" }).click();
  await expect(
    approval.getByRole("button", { name: "Don’t approve" }),
  ).toBeVisible();
  await preview.keyboard.press("Escape");
  await expect(approval).toHaveCount(0);
  await page.getByRole("button", { name: "View requesting device" }).click();
  await preview
    .getByRole("dialog", { name: "Device request declined" })
    .getByRole("button", { name: "Dismiss" })
    .click();
  await expect(
    preview.getByRole("heading", { name: "Unlock this workspace" }),
  ).toBeVisible();
  await expect(
    preview.getByRole("button", { name: "Use recovery key" }),
  ).toBeVisible();
});

test("recovery key can unlock directly and an interrupted download resumes to the chosen folder", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "sync-no-open-workspace-two-accounts",
    "windows",
  );
  await preview.setViewportSize({ width: 640, height: 480 });
  await bring(preview).click();
  await selectOption(account(preview), "private@example.com");
  await preview.getByRole("button", { name: "Open Garden journal" }).click();
  await preview.getByRole("button", { name: "Use recovery key" }).click();
  await preview
    .getByRole("textbox", { name: "Workspace recovery key" })
    .fill("SITUATE-DEMO-0003");
  await preview.getByRole("button", { name: "Unlock", exact: true }).click();
  await preview.getByRole("button", { name: /^Save in/ }).click();
  const path = preview.getByText("/Example/Selected folder/Garden journal", {
    exact: true,
  });
  await expect(path).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("download-location-narrow.png"),
  });
  await selectOption(
    page.getByRole("combobox", { name: "Next download result" }),
    "interrupt",
  );
  await preview.getByRole("button", { name: "Download and open" }).click();
  const interrupted = preview.getByRole("dialog", {
    name: "Download interrupted",
  });
  await interrupted.getByRole("button", { name: "Dismiss" }).click();
  await expect(
    preview.getByRole("heading", { name: "Download paused" }),
  ).toBeVisible();
  await expect(path).toBeVisible();
  const resume = preview.getByRole("button", { name: "Resume download" });
  await expect(resume).toBeFocused();
  await preview.screenshot({ path: info.outputPath("download-paused.png") });
  await resume.press("Enter");
  await expect(
    preview.getByRole("progressbar", { name: "Downloading workspace" }),
  ).toBeVisible();
  await expect(path).toBeVisible();
  await expectSyncIndicatorReady(preview);
});

test("opening an available sync copy reconnects an existing folder instead of downloading again", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await bring(preview).click();
  await selectOption(account(preview), "private@example.com");
  await preview.getByRole("button", { name: "Open Field notes" }).click();
  await expect(
    preview.getByText(/There’s already a local copy on this device/),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Use recovery key" }).click();
  await preview
    .getByRole("textbox", { name: "Workspace recovery key" })
    .fill("SITUATE-DEMO-0001");
  await preview.getByRole("button", { name: "Unlock", exact: true }).click();
  const screen = preview.getByRole("main", {
    name: "Bring a workspace from sync",
  });
  await expect(
    screen.getByText("/Example/Workspaces/Field notes", { exact: true }),
  ).toBeVisible();
  await expect(
    screen.getByRole("button", { name: "Download and open" }),
  ).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("reconnect-existing-folder.png"),
  });
  await screen.getByRole("button", { name: "Reconnect and open" }).click();
  await expectSyncIndicatorReady(preview);
});

test("device approval lets you download to another folder instead of reconnecting the existing copy", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "sync-no-open-workspace-two-accounts",
    "windows",
  );
  await preview.setViewportSize({ width: 640, height: 480 });
  await bring(preview).click();
  await selectOption(account(preview), "private@example.com");
  await preview.getByRole("button", { name: "Open Field notes" }).click();
  await preview
    .getByRole("button", { name: "Approve on another device" })
    .click();
  await page.getByRole("button", { name: "View approval device" }).click();
  await preview
    .getByRole("dialog", { name: "Approve device access" })
    .getByRole("button", { name: "Codes match — approve" })
    .click();
  await page.getByRole("button", { name: "View requesting device" }).click();
  const folder = preview.getByRole("button", { name: /^Save in/ });
  await expect(folder).toBeInViewport({ ratio: 1 });
  await expect(folder).toContainText("/Example/Workspaces");
  await expect(
    preview.getByRole("button", { name: "Reconnect and open" }),
  ).toBeInViewport({ ratio: 1 });
  await preview.screenshot({
    path: info.outputPath("choose-reconnect-or-download.png"),
  });
  await folder.getByText("/Example/Workspaces", { exact: true }).click();
  await expect(folder).toContainText("/Example/Selected folder");
  await expect(folder).toBeFocused();
  await preview.mouse.move(0, 0);
  const destination = preview.getByText(
    "/Example/Selected folder/Field notes",
    { exact: true },
  );
  await expect(destination).toBeVisible();
  await expect(preview.getByRole("progressbar")).toHaveCount(0);
  const download = preview.getByRole("button", { name: "Download and open" });
  await expect(download).toBeInViewport({ ratio: 1 });
  await preview.screenshot({
    path: info.outputPath("new-folder-for-existing-copy.png"),
  });
  await download.click();
  await expect(
    preview.getByRole("progressbar", { name: "Downloading workspace" }),
  ).toBeVisible();
  await expect(destination).toBeVisible();
  await expectSyncIndicatorReady(preview);
});

test("sync stays quiet in the sidebar and flags a conflict when the sidebar is collapsed", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-current");
  await preview.setViewportSize({ width: 1280, height: 750 });
  const sidebar = preview.getByRole("navigation", {
    name: "Workspace navigation",
  });
  const ready = syncIndicator(sidebar, "Up to date");
  const plugins = sidebar.getByRole("button", { name: "Plugins", exact: true });
  const settings = sidebar.getByRole("button", {
    name: "Settings",
    exact: true,
  });
  const collapse = sidebar.getByRole("button", { name: "Collapse sidebar" });
  await expect(ready).toBeVisible();
  await expect(ready.locator(".attention-dot")).toHaveCount(0);
  const [pluginBox, settingsBox, syncBox, collapseBox] = await Promise.all(
    [plugins, settings, ready, collapse].map((control) =>
      control.boundingBox(),
    ),
  );
  expect(settingsBox!.x - (pluginBox!.x + pluginBox!.width)).toBeCloseTo(4);
  expect(
    syncBox!.x - (settingsBox!.x + settingsBox!.width),
  ).toBeGreaterThanOrEqual(8);
  expect(syncBox!.x).toBeCloseTo(collapseBox!.x);
  expect(syncBox!.y).toBeCloseTo(settingsBox!.y);
  expect(syncBox!.y).toBeCloseTo(pluginBox!.y);
  await preview.screenshot({ path: info.outputPath("sync-current.png") });
  await ready.press("Enter");
  const details = preview.getByRole("menu", {
    name: "Synchronization",
    exact: true,
  });
  await expect(
    details.getByRole("group", { name: "Up to date" }),
  ).toBeVisible();
  const settingsItem = details.getByRole("menuitem", {
    name: "Synchronization settings",
  });
  await expect(settingsItem).toBeFocused();
  await expect(settingsItem).toHaveAccessibleDescription(/^Last synced /);
  const lastSync = details.locator("time");
  await expect(lastSync).toHaveAttribute(
    "datetime",
    "2026-10-14T09:18:00.000Z",
  );
  const menuBox = (await details.boundingBox())!;
  expect(menuBox.x + menuBox.width).toBeCloseTo(syncBox!.x + syncBox!.width);
  await preview.screenshot({ path: info.outputPath("sync-details.png") });
  await preview.keyboard.press("Escape");
  await expect(ready).toBeFocused();

  const state = page.getByRole("combobox", { name: "Sync state" });
  await selectOption(state, "sending");
  const sending = syncIndicator(sidebar, "Synchronizing…");
  await expect(sending.locator(".attention-dot")).toHaveCount(0);
  await sending.click();
  await expect(lastSync).toHaveAttribute(
    "datetime",
    "2026-10-14T09:18:00.000Z",
  );
  await expect(
    details.getByRole("group", { name: "Up to date" }),
  ).toBeVisible();
  await expect(lastSync).not.toHaveAttribute(
    "datetime",
    "2026-10-14T09:18:00.000Z",
  );
  await preview.keyboard.press("Escape");

  await collapse.click();
  const navigation = preview.getByRole("button", {
    name: "Workspace navigation: Field notes",
  });
  await expect(navigation).toBeVisible();
  await expect(ready).toHaveCount(0);
  await expect(navigation).not.toHaveAttribute("aria-description");
  await selectOption(state, "offline");
  await expect(navigation).not.toHaveAttribute("aria-description");
  await selectOption(state, "conflict");
  await expect(navigation).toHaveAttribute("aria-description", "Sync conflict");
  await expect(navigation.locator(".attention-dot")).toBeVisible();
  await expect(preview.getByRole("dialog")).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("sync-warning-collapsed.png"),
  });
  await navigation.click();
  const conflict = syncIndicator(sidebar, "Sync conflict");
  await expect(conflict.locator(".attention-dot")).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("sync-warning-sidebar.png"),
  });
  await conflict.click();
  await expect(
    preview.getByRole("heading", { name: "Sync conflicts" }),
  ).toBeVisible();
});

test("sync details work inside the narrow navigation drawer", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-offline", "windows");
  await preview.setViewportSize({ width: 640, height: 480 });
  const navigation = preview.getByRole("button", {
    name: "Workspace navigation: Field notes",
  });
  await expect(navigation).not.toHaveAttribute("aria-description");
  await navigation.click();
  const drawer = preview.getByRole("dialog", { name: "Workspace navigation" });
  const offline = syncIndicator(drawer, "Offline · Changes pending");
  await expect(offline.locator(".attention-dot")).toHaveCount(0);
  await offline.click();
  const details = drawer.getByRole("menu", {
    name: "Synchronization",
    exact: true,
  });
  await expect(
    details.getByText("Offline · Changes pending", { exact: true }),
  ).toBeVisible();
  await expect(details.locator("time")).toHaveAttribute(
    "datetime",
    "2026-10-14T09:18:00.000Z",
  );
  await preview.screenshot({
    path: info.outputPath("sync-offline-drawer.png"),
  });
  await details
    .getByRole("menuitem", { name: "Synchronization settings" })
    .click();
  await expect(drawer).toHaveCount(0);
  await expectSyncStatus(
    preview,
    "private@example.com",
    "Offline · Changes pending",
  );
});

test("offline close preserves local work and conflict review resumes synchronization", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-offline");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await expect(
    syncIndicator(preview, "Offline · Changes pending"),
  ).toBeVisible();
  await preview
    .getByRole("button", { name: "Workspace menu", exact: true })
    .click();
  await preview
    .getByRole("menuitem", { name: "Close workspace", exact: true })
    .click();
  const close = preview.getByRole("dialog", { name: "Changes still to sync" });
  await expect(close).toBeVisible();
  await preview.screenshot({ path: info.outputPath("close-offline.png") });
  await close.getByRole("button", { name: "Keep waiting" }).click();
  const waiting = preview.getByRole("dialog", {
    name: "Waiting for synchronization",
  });
  await waiting.getByRole("button", { name: "Cancel closing" }).click();
  await expect(
    syncIndicator(preview, "Offline · Changes pending"),
  ).toBeVisible();
  await selectOption(
    page.getByRole("combobox", { name: "Sync state" }),
    "conflict",
  );
  await syncIndicator(preview, "Sync conflict").click();
  await preview.getByRole("radio", { name: /Other device/ }).check();
  await preview.screenshot({ path: info.outputPath("conflict.png") });
  await preview.getByRole("button", { name: "Keep selected version" }).click();
  await expect(
    preview.getByText("Kept the other device’s version of Weekend plan.md."),
  ).toBeVisible();
  await expectSyncStatus(preview, "private@example.com");
  await selectOption(
    page.getByRole("combobox", { name: "Sync state" }),
    "limit",
  );
  const limit = preview.getByRole("dialog", {
    name: "Synchronization storage limit reached",
  });
  await limit.getByRole("button", { name: "Dismiss" }).click();
  const blocked = syncIndicator(preview, "Storage limit · Changes pending");
  await expect(blocked).toBeVisible();
  await blocked.click();
  await expect(limit).toBeVisible();
  await limit.getByRole("button", { name: "Dismiss" }).click();
  await expect(blocked).toBeFocused();
  await preview
    .getByRole("button", { name: "Workspace menu", exact: true })
    .click();
  await preview
    .getByRole("menuitem", { name: "Close workspace", exact: true })
    .click();
  await close.getByRole("button", { name: "Close now" }).click();
  await expect(preview.getByText("Field notes", { exact: true })).toBeVisible();
});

test("device revocation, key replacement, and local stop affect only the targeted workspace", async ({
  page,
}) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1180, height: 750 });
  await preview
    .getByRole("button", { name: "Remove access for Home Mac" })
    .click();
  const revoke = preview.getByRole("dialog", { name: "Remove device access?" });
  await revoke.getByRole("button", { name: "Remove access" }).click();
  await expect(preview.getByText("Home Mac", { exact: true })).toHaveCount(0);
  await preview.getByRole("button", { name: "Replace recovery key" }).click();
  const key = preview.getByRole("dialog", { name: "Save a recovery key" });
  await expect(
    key.getByText(/Once the new key is active, the previous key won’t work/),
  ).toBeVisible();
  await key.getByRole("checkbox").check();
  await key.getByRole("button", { name: "Replace recovery key" }).click();
  await expect(key).toHaveCount(0);
  await preview
    .getByRole("button", { name: "Stop syncing on this device" })
    .click();
  await preview
    .getByRole("dialog", { name: "Stop syncing on this device?" })
    .getByRole("button", { name: "Stop syncing" })
    .click();
  await expect(
    preview.getByText("Only on this device", { exact: true }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Reconnect this copy" }).click();
  const reconnect = preview.getByRole("dialog");
  await selectOption(account(reconnect), "private@example.com");
  await reconnect.getByRole("button", { name: "Continue" }).click();
  await reconnect
    .getByRole("button", { name: "Field notes", exact: true })
    .click();
  await reconnect.getByRole("button", { name: "Use recovery key" }).click();
  await reconnect
    .getByRole("textbox", { name: "Workspace recovery key" })
    .fill("SITUATE-DEMO-0010");
  await reconnect.getByRole("button", { name: "Unlock", exact: true }).click();
  await expect(
    reconnect.getByText("/Example/Workspaces/Field notes", { exact: true }),
  ).toBeVisible();
  await reconnect.getByRole("button", { name: "Reconnect and open" }).click();
  await expectSyncStatus(preview, "private@example.com");
});

test("account and server deletion leave local copies and other accounts alone", async ({
  page,
}) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await preview.setViewportSize({ width: 920, height: 700 });
  await applicationActions(preview).click();
  await preview.getByRole("menuitem", { name: "Synchronization" }).click();
  await selectOption(account(preview), "private@example.com");
  await preview
    .getByRole("button", { name: "View devices for Garden journal" })
    .click();
  await expect(
    preview.getByRole("button", { name: "Download a copy" }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Delete synced copy" }).click();
  await preview
    .getByRole("dialog", { name: "Delete synced copy?" })
    .getByRole("button", { name: "Delete synced copy" })
    .click();
  await expect(
    preview.getByRole("button", { name: "View devices for Garden journal" }),
  ).toHaveCount(0);
  await preview.getByRole("button", { name: "Manage account" }).click();
  await preview.getByRole("button", { name: "Delete account" }).click();
  const confirm = preview.getByRole("dialog", {
    name: "Delete Situate account?",
  });
  await expect(confirm.getByText("Field notes", { exact: true })).toBeVisible();
  await confirm
    .getByRole("button", { name: "Continue to verification" })
    .click();
  await preview.getByRole("textbox", { name: "Email code" }).fill("123456");
  await preview.getByRole("button", { name: "Verify code" }).click();
  await confirm.getByRole("button", { name: "Delete account" }).click();
  await selectOption(account(preview), "work@example.com");
  await expect(
    preview.getByRole("button", { name: "View devices for Reading room" }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Back to workspaces" }).click();
  await expect(preview.getByText("Field notes", { exact: true })).toBeVisible();
});

test("a locked workspace can restart from a local copy but not without one", async ({
  page,
}) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await bring(preview).click();
  await selectOption(account(preview), "private@example.com");
  await preview.getByRole("button", { name: "Open Garden journal" }).click();
  await preview
    .getByRole("button", { name: "Can’t unlock this workspace?", exact: true })
    .click();
  await expect(
    preview.getByText(/this workspace can’t be recovered/),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Back", exact: true }).click();
  await preview.getByRole("button", { name: "Back", exact: true }).click();
  await preview.getByRole("button", { name: "Open Field notes" }).click();
  await preview
    .getByRole("button", { name: "Can’t unlock this workspace?", exact: true })
    .click();
  await preview
    .getByRole("button", { name: "Restart sync from a local copy" })
    .click();
  await expect(
    preview
      .getByRole("main", { name: "Bring a workspace from sync" })
      .getByText("/Example/Workspaces/Field notes", { exact: true }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Continue", exact: true }).click();
  await preview
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await preview.getByRole("button", { name: "Start synchronization" }).click();
  await expectSyncIndicatorReady(preview);
});

test("settings categories use the history of the pane they are opened in", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1500, height: 820 });
  await preview.getByRole("button", { name: "Manage account" }).click();
  await preview.getByRole("button", { name: "Pane layout: Settings" }).click();
  await preview.getByRole("button", { name: "Add pane to the right" }).click();
  await preview
    .getByRole("region", { name: "Pane: New pane", exact: true })
    .getByRole("button", { name: "All views" })
    .click();
  await preview
    .getByRole("region", { name: "Pane: All views", exact: true })
    .getByRole("button", { name: "Settings", exact: true })
    .click();
  const right = preview
    .getByRole("region", { name: "Pane: Settings", exact: true })
    .nth(1);
  await right
    .getByRole("navigation", { name: "Settings categories" })
    .getByRole("button", { name: "Language & formats" })
    .click();
  await expect(
    right.getByRole("heading", { name: "Language & formats" }),
  ).toBeVisible();
  await right.getByRole("button", { name: "All settings" }).click();
  await expect(
    right.getByRole("navigation", { name: "Settings categories" }),
  ).toBeVisible();
  await right.getByRole("button", { name: "Back in this pane" }).click();
  await expect(
    right.getByRole("heading", { name: "Language & formats" }),
  ).toBeVisible();
  await expect(
    preview.getByRole("region", { name: "Situate account" }),
  ).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("settings-in-two-panes.png"),
  });
});

test("changing a sign-in address and signing out do not unlink the workspace", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1280, height: 800 });
  const manage = preview.getByRole("button", { name: "Manage account" });
  await manage.click();
  const accountSettings = preview.getByRole("region", {
    name: "Situate account",
  });
  await expect(
    accountSettings.getByRole("heading", { name: "Situate account" }),
  ).toBeFocused();
  await preview.screenshot({ path: info.outputPath("account-settings.png") });
  await expect(
    accountSettings.getByRole("button", { name: /Back/ }),
  ).toHaveCount(0);
  const history = preview.getByRole("group", { name: "Pane history" });
  const back = history.getByRole("button", { name: "Back in this pane" });
  const forward = history.getByRole("button", { name: "Forward in this pane" });
  await back.press("Enter");
  await expect(manage).toBeVisible();
  await back.click();
  await expect(
    preview.getByRole("region", { name: "Settings", exact: true }),
  ).toHaveCount(0);
  await expect(back).toBeDisabled();
  await forward.click();
  await expect(manage).toBeVisible();
  await forward.click();
  await expect(accountSettings).toBeVisible();
  await expect(preview.getByRole("dialog")).toHaveCount(0);
  await expect(forward).toBeDisabled();
  await preview.getByRole("button", { name: "Change email address" }).click();
  await preview
    .getByRole("textbox", { name: "New email address" })
    .fill("personal@example.com");
  await preview.getByRole("button", { name: "Send code" }).click();
  await preview
    .getByRole("dialog", { name: "Verify your email address" })
    .getByRole("button", { name: "Back", exact: true })
    .click();
  await expect(
    preview
      .getByRole("dialog", { name: "Change email address" })
      .getByRole("textbox", { name: "New email address" }),
  ).toHaveValue("personal@example.com");
  await preview.getByRole("button", { name: "Send code" }).click();
  await preview.getByRole("textbox", { name: "Email code" }).fill("123456");
  await preview.getByRole("button", { name: "Verify code" }).click();
  await expect(
    accountSettings.getByText("personal@example.com", { exact: true }),
  ).toBeVisible();
  await accountSettings
    .getByRole("button", { name: "Sign out on all devices" })
    .click();
  await preview
    .getByRole("dialog", { name: "Sign out on all devices?" })
    .getByRole("button", { name: "Sign out on all devices" })
    .click();
  await expect(
    overview(preview).getByRole("heading", { name: "Synchronization paused" }),
  ).toBeVisible();
  await expect(
    overview(preview).getByText("Not signed in to personal@example.com.", {
      exact: true,
    }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Sign in again" }).click();
  const dialog = preview.getByRole("dialog");
  await expect(
    dialog.getByRole("textbox", { name: "Email address" }),
  ).toHaveValue("personal@example.com");
  await dialog.getByRole("button", { name: "Send code" }).click();
  await dialog.getByRole("textbox", { name: "Email code" }).fill("123456");
  await dialog.getByRole("button", { name: "Verify code" }).click();
  await expectSyncStatus(preview, "personal@example.com");
});
