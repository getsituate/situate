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

const accountCategory = (preview: Page) =>
  preview
    .getByRole("navigation", { name: "Settings categories" })
    .getByRole("button", { name: "Situate account" });

const overview = (preview: Page) =>
  preview.getByRole("region", { name: "Synchronization status" });

async function expectSyncStatus(
  preview: Page,
  address: string,
  status = "Up to date",
) {
  await expect(
    overview(preview).getByRole("heading", { name: status, exact: true }),
  ).toBeVisible();
  await expect(
    overview(preview).getByText(address, { exact: true }),
  ).toBeVisible();
  await checkSyncHelp(preview, "About synchronization", "automatically");
}

async function checkSyncHelp(
  preview: Page,
  name: string,
  ...details: string[]
) {
  const button = preview.getByRole("button", { name, exact: true });
  const help = preview.getByRole("dialog", { name, exact: true });
  await expect(button).toHaveAttribute("aria-expanded", "false");
  await button.press("Enter");
  await expect(help).toBeInViewport({ ratio: 1 });
  for (const detail of details) await expect(help).toContainText(detail);
  await preview.keyboard.press("Escape");
  await expect(help).not.toBeVisible();
  await expect(button).toBeFocused();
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

const setupAccount = (dialog: Locator, address: string) =>
  dialog.getByRole("button", { name: address, exact: true });

const account = (preview: Page | Locator) =>
  preview.getByRole("combobox", { name: "Situate account" });
const applicationActions = (preview: Page) =>
  preview.getByRole("button", { name: "Application actions" });
const bring = (preview: Page) =>
  preview.getByRole("button", { name: /Bring a workspace from sync/ });

const accountActions = (preview: Page, address: string) =>
  preview.getByRole("button", {
    name: "Account actions for " + address,
    exact: true,
  });

async function chooseAccountAction(
  preview: Page,
  address: string,
  action: string,
) {
  await accountActions(preview, address).click();
  await preview.getByRole("menuitem", { name: action, exact: true }).click();
}

async function signIn(surface: Page | Locator, address: string) {
  await surface.getByLabel("Email address").fill(address);
  await surface.getByRole("button", { name: "Send code" }).click();
  await surface.getByLabel("Email code", { exact: true }).fill("123456");
  await surface.getByRole("button", { name: "Verify code" }).click();
}

test("a new sign-in leaves an unavailable connection unchanged until local use and setup are confirmed", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-service-changed");
  await preview.setViewportSize({ width: 1040, height: 700 });
  const status = overview(preview);
  const heading = status.getByRole("heading");
  await expect(heading).toHaveText("Previous synchronization unavailable");
  await expect(status).toContainText(
    "Previously connected account: private@example.com",
  );
  await preview.screenshot({
    path: info.outputPath("previous-sync-service.png"),
  });

  await status.getByRole("button", { name: "Situate account" }).click();
  const signInView = preview.getByRole("region", { name: "Situate account" });
  await expect(signInView.getByRole("list")).toHaveCount(0);
  await expect(status).toHaveCount(0);
  await signInView
    .getByRole("button", { name: "Sign in", exact: true })
    .click();
  const signInDialog = preview.getByRole("dialog");
  await signIn(signInDialog, "private@example.com");
  await expect(signInDialog).toHaveAccessibleName("Create a Situate account");
  await signInDialog.getByRole("button", { name: "Create account" }).click();
  await expect(signInDialog).toHaveCount(0);
  await expect(signInView.getByRole("listitem")).toHaveText(
    "private@example.com",
  );
  await expect(accountActions(preview, "private@example.com")).toBeFocused();
  await preview.screenshot({
    path: info.outputPath("separate-situate-account.png"),
  });
  await preview
    .getByRole("button", { name: "Synchronization", exact: true })
    .click();
  await expect(heading).toHaveText("Previous synchronization unavailable");
  await expect(
    status.getByRole("button", { name: "Set up synchronization again" }),
  ).toHaveCount(0);

  const stayLocal = status.getByRole("button", {
    name: "Keep working locally",
  });
  const confirmation = preview.getByRole("dialog", {
    name: "Use this workspace locally?",
  });
  await stayLocal.click();
  await expect(confirmation).toContainText("Field notes");
  await confirmation.getByRole("button", { name: "Cancel" }).click();
  await expect(heading).toHaveText("Previous synchronization unavailable");
  await stayLocal.click();
  await confirmation
    .getByRole("button", { name: "Keep working locally" })
    .click();
  await expect(heading).toHaveText("Sync is off on this device");
  await expect(heading).toBeFocused();

  await status
    .getByRole("button", { name: "Set up synchronization again" })
    .click();
  const setup = preview.getByRole("dialog", { name: "Choose an account" });
  await setupAccount(setup, "private@example.com").click();
  const key = preview.getByRole("dialog", { name: "Save a recovery key" });
  await expect(key).toContainText("Sync to: private@example.com");
  await expect(key).toContainText(
    "Local folder: /Example/Workspaces/Field notes",
  );
  await expect(key).toContainText("This creates a new online copy.");
  await key
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await key.getByRole("button", { name: "Start synchronization" }).click();
  await expectSyncStatus(preview, "private@example.com");
});

test("uncertain access still offers the local exit after an unsuccessful check", async ({
  page,
}) => {
  const preview = await open(page, "sync-settings-access-unknown");
  await preview.setViewportSize({ width: 720, height: 700 });
  const status = overview(preview);
  await status.getByRole("button", { name: "Check again" }).click();
  const error = preview.getByRole("dialog", {
    name: "Previous synchronization unavailable",
  });
  await expect(error).toContainText("couldn’t verify access");
  await error.getByRole("button", { name: "Close" }).click();
  await expect(
    status.getByRole("button", { name: "Keep working locally" }),
  ).toBeVisible();
  await expect(status).not.toContainText("was deleted");
});

test("the chooser exposes sign-in separately from synced workspaces", async ({
  page,
}) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await preview.setViewportSize({ width: 920, height: 700 });
  await applicationActions(preview).click();
  await preview.getByRole("menuitem", { name: "Situate account" }).click();
  const settings = preview.getByRole("region", { name: "Situate account" });
  await expect(settings.getByRole("listitem")).toHaveText([
    "private@example.com",
    "work@example.com",
  ]);
  await chooseAccountAction(
    preview,
    "work@example.com",
    "Sign out on all devices",
  );
  const confirm = preview.getByRole("dialog");
  await expect(confirm).toContainText("work@example.com");
  await expect(confirm).not.toContainText("private@example.com");
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(accountActions(preview, "work@example.com")).toBeFocused();
  await settings.getByRole("button", { name: "Add another account" }).click();
  await signIn(confirm, "new@example.com");
  await expect(confirm).toHaveAccessibleName("Create a Situate account");
  await confirm.press("Escape");
  await expect(settings.getByRole("listitem")).toHaveCount(2);
  await expect(
    settings.getByRole("button", { name: "Add another account" }),
  ).toBeFocused();
  await expect(
    preview.getByRole("button", { name: /Manage (Field notes|Reading room)/ }),
  ).toHaveCount(0);
  await preview.getByRole("button", { name: "Back to workspaces" }).click();
  await expect(applicationActions(preview)).toBeFocused();
});

test("account sign-in returns to the address list without starting synchronization", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-signed-out", "windows");
  await preview.setViewportSize({ width: 1280, height: 800 });
  const categories = preview.getByRole("navigation", {
    name: "Settings categories",
  });
  await categories.getByRole("button", { name: "Situate account" }).click();
  const settings = preview.getByRole("region", { name: "Situate account" });
  const dialog = preview.getByRole("dialog");
  await expect(settings.getByRole("button")).toHaveCount(1);
  await preview.screenshot({ path: info.outputPath("account-signed-out.png") });
  await settings.getByRole("button", { name: "Sign in" }).click();
  await signIn(dialog, "private@example.com");
  await expect(dialog).toHaveCount(0);
  await expect(settings.getByRole("listitem")).toHaveText(
    "private@example.com",
  );
  await expect(settings).not.toContainText(/sync|sign out|delete|code/i);
  await preview.screenshot({ path: info.outputPath("account-signed-in.png") });

  const address =
    "a.long.address.for.personal.projects.and.reading.notes@example.com";
  await settings.getByRole("button", { name: "Add another account" }).click();
  await signIn(dialog, address);
  await expect(dialog).toHaveAccessibleName("Create a Situate account");
  await dialog.getByRole("button", { name: "Create account" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(settings.getByRole("listitem")).toHaveText([
    "private@example.com",
    address,
  ]);
  const actions = accountActions(preview, address);
  await expect(actions).toBeFocused();
  await actions.press("Enter");
  const menu = preview.getByRole("menu");
  await expect(menu.getByRole("menuitem")).toHaveText([
    "Signed-in devices",
    "Sign in with a new code",
    "Sign out on this device",
    "Sign out on all devices",
    "Delete account",
  ]);
  await preview.screenshot({ path: info.outputPath("account-menu.png") });
  await preview.keyboard.press("ArrowDown");
  await preview.keyboard.press("ArrowDown");
  await expect(
    menu.getByRole("menuitem", { name: "Sign out on this device" }),
  ).toBeFocused();
  await preview.keyboard.press("Escape");
  await expect(actions).toBeFocused();
  await actions.press("ArrowUp");
  await expect(
    menu.getByRole("menuitem", { name: "Delete account" }),
  ).toBeFocused();
  await preview.keyboard.press("Escape");
  await preview.setViewportSize({ width: 430, height: 600 });
  await expect(actions).toBeInViewport();
  expect(
    await settings.evaluate((el) => el.scrollWidth <= el.clientWidth),
  ).toBe(true);
  await preview.screenshot({ path: info.outputPath("account-narrow.png") });
  await chooseAccountAction(preview, address, "Sign in with a new code");
  await expect(dialog).toContainText(address);
  await expect(dialog.getByRole("textbox")).toHaveCount(0);
  await dialog.getByRole("button", { name: "Send code" }).click();
  const code = dialog.getByLabel("Email code", { exact: true });
  await expect(code).toBeFocused();
  await code.fill("123456");
  await code.press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(actions).toBeFocused();
  await expect(settings.getByRole("listitem")).toHaveCount(2);
  await chooseAccountAction(preview, address, "Sign out on this device");
  await expect(dialog).toHaveCount(0);
  await expect(settings.getByRole("listitem")).toHaveText([
    "private@example.com",
  ]);
  await expect(
    settings.getByRole("button", { name: "Add another account" }),
  ).toBeFocused();
  await preview.setViewportSize({ width: 1280, height: 800 });
  await categories
    .getByRole("button", { name: "Synchronization", exact: true })
    .click();
  await expect(overview(preview).getByRole("heading")).toHaveText(
    "Sync is off on this device",
  );
});

test("signed-out setup is scoped to the current workspace", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-signed-out");
  await preview.setViewportSize({ width: 1040, height: 700 });
  const status = overview(preview);
  await expect(
    status.getByRole("heading", { name: "Sync is off on this device" }),
  ).toBeVisible();
  await expect(status.getByText("Field notes", { exact: true })).toHaveCount(0);
  await expect(
    status.getByText(/Your files and changes stay on this device/),
  ).toBeVisible();
  await expect(
    status.getByText(/could lose files you haven’t copied elsewhere/),
  ).toBeVisible();
  await expect(
    status.getByText(/Setup creates an end-to-end encrypted online copy/),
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
  await expect(setupAccount(dialog, "private@example.com")).toBeVisible();
  await preview.screenshot({ path: info.outputPath("setup-account.png") });
  await setupAccount(dialog, "private@example.com").click();
  await expect(dialog).toHaveAccessibleName("Save a recovery key");
  await expect(dialog.getByText("Field notes", { exact: true })).toHaveCount(0);
  await dialog.getByRole("button", { name: "Back" }).click();
  await expect(setupAccount(dialog, "private@example.com")).toBeVisible();
  await preview.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(trigger).toBeFocused();
  await expect(
    status.getByRole("heading", {
      name: "Sync is off on this device",
      exact: true,
    }),
  ).toBeVisible();
});

test("an existing sign-in opens account selection but leaves synchronization off", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-signed-in");
  await preview.setViewportSize({ width: 1280, height: 780 });
  const status = overview(preview);
  await expect(
    status.getByRole("heading", {
      name: "Sync is off on this device",
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    status.getByText("private@example.com", { exact: true }),
  ).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("local-workspace-signed-in.png"),
  });

  const reconnect = status.getByRole("button", {
    name: "Connect to an existing online copy",
  });
  await reconnect.hover();
  await preview.screenshot({ path: info.outputPath("reconnect-hover.png") });
  await reconnect.press("Enter");
  const dialog = preview.getByRole("dialog", { name: "Choose an account" });
  await expect(setupAccount(dialog, "private@example.com")).toBeVisible();
  await preview.keyboard.press("Escape");
  await expect(reconnect).toBeFocused();

  await status.getByRole("button", { name: "Set up synchronization" }).click();
  await expect(setupAccount(dialog, "private@example.com")).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Add another account" }),
  ).toBeVisible();
  await setupAccount(dialog, "private@example.com").click();
  await expect(
    preview.getByRole("dialog", { name: "Save a recovery key" }),
  ).toBeVisible();
  await preview.keyboard.press("Escape");
  await expect(
    status.getByRole("heading", { name: "Sync is off on this device" }),
  ).toBeVisible();
});

test("setup shows which account will sync and keeps it visible after upload", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-local-two-accounts");
  await preview.setViewportSize({ width: 1040, height: 700 });
  const trigger = overview(preview).getByRole("button", {
    name: "Set up synchronization",
  });
  await trigger.click();
  const dialog = preview.getByRole("dialog");
  await expect(dialog).toHaveAccessibleName("Choose an account");
  const personal = setupAccount(dialog, "private@example.com");
  const work = setupAccount(dialog, "work@example.com");
  await expect(personal).toBeVisible();
  await expect(work).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("choose-sync-account.png"),
  });
  await personal.click();
  await expect(dialog).toHaveAccessibleName("Save a recovery key");
  await dialog.getByRole("button", { name: "Back" }).click();
  await work.click();
  await expect(
    dialog.getByText("work@example.com", { exact: true }),
  ).toBeVisible();
  await dialog
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await dialog.getByRole("button", { name: "Start synchronization" }).click();
  const status = overview(preview);
  await expect(
    status.getByText("work@example.com", { exact: true }),
  ).toBeVisible();
  await expect(status.locator("time")).toBeVisible();
  await expect(
    status.getByText("private@example.com", { exact: true }),
  ).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("chosen-sync-account.png"),
  });
});

test("long addresses wrap in the account list and the status card", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "sync-settings-local-two-accounts",
    "windows",
  );
  await preview.setViewportSize({ width: 390, height: 700 });
  const status = overview(preview);
  await status.getByRole("button", { name: "Set up synchronization" }).click();
  const dialog = preview.getByRole("dialog");
  await dialog.getByRole("button", { name: "Add another account" }).click();
  const address =
    "a.long.address.for.personal.projects.and.reading.notes@example.com";
  await signIn(dialog, address);
  await dialog.getByRole("button", { name: "Create account" }).click();
  const choice = setupAccount(dialog, address);
  await expect(choice).toBeInViewport({ ratio: 1 });
  expect(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await preview.screenshot({ path: info.outputPath("long-account-list.png") });
  await choice.click();
  await dialog
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await dialog.getByRole("button", { name: "Start synchronization" }).click();
  await expect(status.getByText(address, { exact: true })).toBeVisible();
  await expect(status.locator("time")).toBeVisible();
  expect(await status.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await preview.screenshot({
    path: info.outputPath("long-account-status.png"),
  });
});

test("setup can add or select another account without changing the workspace", async ({
  page,
  browserName,
}, info) => {
  const preview = await open(page, "sync-settings-signed-out", "windows");
  await preview.setViewportSize({ width: 640, height: 480 });
  const reconnect = overview(preview).getByRole("button", {
    name: "Connect to an existing online copy",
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
  await expect(setupAccount(dialog, "private@example.com")).toBeVisible();
  await dialog.getByRole("button", { name: "Add another account" }).click();
  await signIn(dialog, "work@example.com");
  await expect(setupAccount(dialog, "work@example.com")).toBeVisible();
  await expect(setupAccount(dialog, "private@example.com")).toBeVisible();
  await dialog.getByRole("button", { name: "Close setup" }).click();
  await expect(trigger).toBeFocused();
  await trigger.click();
  const work = setupAccount(dialog, "work@example.com");
  await expect(setupAccount(dialog, "private@example.com")).toBeVisible();
  await expect(work).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("setup-account-narrow.png"),
  });
  await setupAccount(dialog, "private@example.com").press(
    browserName === "webkit" ? "Alt+Tab" : "Tab",
  );
  await expect(work).toBeFocused();
  await work.press("Enter");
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

test("local and online actions stay distinct in narrow settings", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-two-accounts", "windows");
  await preview.setViewportSize({ width: 420, height: 720 });
  const status = overview(preview);
  await expectSyncStatus(preview, "private@example.com");
  await expect(status.getByText("This device", { exact: true })).toHaveCount(0);
  await expect(status.getByText(/Encrypted online copy for/)).not.toBeVisible();
  await expect(
    status.getByText("work@example.com", { exact: true }),
  ).toHaveCount(0);
  await expect(
    status.getByText(/Bring a workspace from sync/),
  ).not.toBeVisible();
  await expect(
    status.getByText(/Can’t unlock this workspace/),
  ).not.toBeVisible();
  await expect(
    preview.getByText(
      "Local files stay on each device. Changes stored only online will be lost.",
    ),
  ).toBeVisible();
  await expect(
    status.getByRole("button", { name: "Stop syncing on this device" }),
  ).toBeVisible();
  await expect(
    status.getByRole("button", { name: "Delete online copy" }),
  ).toHaveCount(0);
  await expect(
    preview.getByRole("button", { name: "Remove access for Home Mac" }),
  ).toHaveCount(0);
  await expect(
    preview.getByRole("button", { name: "Delete online copy" }),
  ).toBeVisible();
  expect(
    await status.evaluate(
      (element) => element.scrollWidth <= element.clientWidth,
    ),
  ).toBe(true);
  await preview.screenshot({
    path: info.outputPath("sync-locations-narrow.png"),
  });
  await expect(status.locator("time")).toHaveAttribute(
    "datetime",
    "2026-10-14T09:18:00.000Z",
  );
  await checkSyncHelp(
    preview,
    "How to connect another device",
    "Bring a workspace from sync",
    "private@example.com",
    "Approve on another device",
    "codes match",
  );
  await checkSyncHelp(
    preview,
    "About the recovery key",
    "unlock this workspace",
    "old key",
    "no longer",
  );
  const requests = status.getByRole("button", {
    name: "Review device requests",
  });
  await requests.press("Enter");
  const inbox = preview.getByRole("dialog", { name: "Device requests" });
  await expect(inbox).toContainText("No device requests.");
  await expect(inbox).toContainText("Approve on another device");
  await preview.keyboard.press("Escape");
  await expect(requests).toBeFocused();
  await requests.click();
  await inbox.getByRole("button", { name: "Close" }).click();
  await expect(inbox).not.toBeVisible();
  await expect(
    status.getByRole("button", { name: "Restart sync from a local copy" }),
  ).toHaveCount(0);
});

test("two open workspaces retain separate linked accounts without device lists", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1280, height: 800 });
  await expectSyncStatus(preview, "private@example.com");
  await expect(
    preview.getByRole("button", { name: "Manage account" }),
  ).toHaveCount(0);
  await expect(
    overview(preview).getByRole("button", { name: "Replace recovery key" }),
  ).toBeVisible();
  await expect(preview.getByText("Home Mac", { exact: true })).toHaveCount(0);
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
  await checkSyncHelp(
    preview,
    "How to connect another device",
    "work@example.com",
  );
  await expect(preview.getByText("Office laptop", { exact: true })).toHaveCount(
    0,
  );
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

test("account selection scopes online copy management without opening a workspace", async ({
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
    preview.getByRole("button", { name: "Manage Field notes" }),
  ).toHaveCount(0);
  await preview.screenshot({ path: info.outputPath("account-workspaces.png") });
  await preview.getByRole("button", { name: "Manage Reading room" }).click();
  await expect(preview.getByText("Office laptop", { exact: true })).toHaveCount(
    0,
  );
  await preview
    .getByRole("button", { name: "Back to synchronization" })
    .click();
  await expect(
    preview.getByRole("heading", { name: "Synced workspaces" }),
  ).toBeFocused();
  await preview.getByRole("button", { name: "Back to workspaces" }).click();
  await expect(applicationActions(preview)).toBeFocused();
});

test("signed-in devices distinguish duplicate names and require a new selection after a replacement", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await preview.setViewportSize({ width: 1180, height: 750 });
  await applicationActions(preview).click();
  await preview.getByRole("menuitem", { name: "Situate account" }).click();
  await chooseAccountAction(
    preview,
    "private@example.com",
    "Signed-in devices",
  );
  const devices = preview.getByRole("dialog", { name: "Signed-in devices" });
  await expect(devices).toContainText("private@example.com");
  await expect(devices).not.toContainText("Office laptop");
  await expect(
    devices
      .getByRole("listitem")
      .filter({ hasText: "This device" })
      .getByRole("button"),
  ).toHaveCount(0);
  await expect(devices).toContainText("Travel Mac (sign-in 1)");
  const remote = devices
    .getByRole("listitem")
    .filter({ hasText: "Travel Mac (sign-in 2)" })
    .getByRole("button", { name: "Sign out" });
  await expect(remote).toBeVisible();
  await preview.screenshot({ path: info.outputPath("signed-in-devices.png") });
  await remote.click();
  const confirm = preview.getByRole("dialog", {
    name: "Sign out on the selected device?",
  });
  await expect(confirm).toContainText("Travel Mac (sign-in 2)");
  await expect(confirm).toContainText("private@example.com");
  await expect(confirm).toContainText("all of this account’s workspaces");
  await expect(confirm).toContainText("Files and keys stay on the device.");
  await confirm.press("Escape");
  await expect(remote).toBeFocused();
  await preview.setViewportSize({ width: 360, height: 640 });
  expect(await devices.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await remote.click();
  await page
    .getByRole("button", { name: "Sign in again on the selected device" })
    .click();
  const accept = confirm.getByRole("button", { name: "Sign out", exact: true });
  await expect(accept).toBeInViewport();
  await preview.screenshot({
    path: info.outputPath("remote-sign-out-narrow.png"),
  });
  await accept.click();
  await expect(devices.getByRole("status")).toContainText(
    "no longer available",
  );
  await expect(remote).toHaveCount(0);
  const replacement = devices
    .getByRole("listitem")
    .filter({ hasText: "Travel Mac (sign-in 3)" })
    .getByRole("button");
  await replacement.click();
  await selectOption(
    page.getByRole("combobox", { name: "Next management result" }),
    "still-active",
  );
  await accept.click();
  const issue = preview.getByRole("dialog", {
    name: "Couldn’t confirm sign-out",
  });
  await expect(issue).toContainText("still active");
  await issue.getByRole("button", { name: "Close" }).click();
  await devices.getByRole("button", { name: "Refresh" }).click();
  await replacement.click();
  await selectOption(
    page.getByRole("combobox", { name: "Next management result" }),
    "unconfirmed",
  );
  await accept.click();
  await expect(issue).toContainText("Refresh the list");
  await issue.getByRole("button", { name: "Close" }).click();
  await expect(
    devices.getByRole("button", { name: "Sign out", exact: true }),
  ).toHaveCount(0);
  await devices.getByRole("button", { name: "Refresh" }).click();
  await expect(devices.getByRole("status")).toContainText("no longer active");
  await expect(devices.getByText("Travel Mac", { exact: true })).toBeVisible();
  await devices.getByRole("button", { name: "Close" }).click();
  await expect(accountActions(preview, "private@example.com")).toBeFocused();
  await chooseAccountAction(preview, "work@example.com", "Signed-in devices");
  await expect(devices).toContainText("Office laptop");
  await expect(devices).not.toContainText("Travel Mac");
  await devices.getByRole("button", { name: "Sign out", exact: true }).click();
  await selectOption(
    page.getByRole("combobox", { name: "Next management result" }),
    "lost-reply",
  );
  await accept.click();
  await expect(devices.getByRole("status")).toContainText("no longer active");
  await expect(devices).not.toContainText("Office laptop");
});

test("inbox recovery is reachable without an account and leaves sign-in intact", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-no-open-workspace", "windows");
  await preview.setViewportSize({ width: 640, height: 520 });
  await applicationActions(preview).click();
  await preview.getByRole("menuitem", { name: "Synchronization" }).click();
  const address = preview.getByRole("textbox", { name: "Email address" });
  await address.fill("private@example.com");
  const help = preview.getByRole("button", {
    name: "Can’t access your email?",
  });
  const recovery = preview.getByRole("dialog", {
    name: "Recover account access",
  });
  await help.click();
  await expect(recovery.getByText(/Contact support/)).toBeVisible();
  await expect(recovery).not.toContainText("change your email address");
  await expect(
    recovery.getByText(/Don’t share sign-in codes or recovery keys/),
  ).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("sign-in-recovery-windows.png"),
  });
  await recovery.getByRole("button", { name: "Done" }).click();
  await expect(help).toBeFocused();
  await expect(address).toHaveValue("private@example.com");
  await preview.getByRole("button", { name: "Send code" }).click();
  await help.click();
  await recovery.press("Escape");
  await expect(help).toBeFocused();
  await preview.getByRole("textbox", { name: "Email code" }).fill("123456");
  await preview.getByRole("button", { name: "Verify code" }).click();
  await expect(
    preview.getByRole("button", { name: "Manage Garden journal" }),
  ).toBeVisible();
});

test("an interrupted upload keeps its progress and explains continuation on demand", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-upload-interrupted");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await syncIndicator(preview, "Upload interrupted").click();
  const menu = preview.getByRole("menu", { name: "Synchronization" });
  await expect(menu.getByText("240 MB of 640 MB")).toBeVisible();
  const settings = menu.getByRole("menuitem", {
    name: "Synchronization settings",
  });
  await expect(settings).toHaveAccessibleDescription("240 MB of 640 MB");
  await preview.screenshot({
    path: info.outputPath("upload-interrupted-menu.png"),
  });
  await settings.click();

  await expect(
    overview(preview).getByRole("heading", { name: "Upload interrupted" }),
  ).toBeVisible();
  const progress = overview(preview).getByRole("progressbar", {
    name: "Upload progress",
  });
  await expect(progress).toHaveAttribute("aria-valuemax", "640");
  await expect(progress).toHaveAttribute("aria-valuenow", "240");
  await expect(progress).toHaveAttribute("aria-valuetext", "240 MB of 640 MB");
  const explanation = preview.getByText(
    /The upload resumes when you’re back online/,
  );
  await expect(explanation).not.toBeVisible();
  await preview.screenshot({ path: info.outputPath("upload-interrupted.png") });

  await preview.setViewportSize({ width: 640, height: 520 });
  await expect(progress).toBeInViewport({ ratio: 1 });
  const barFraction = await progress.evaluate(
    (bar) =>
      bar.firstElementChild!.getBoundingClientRect().width /
      bar.getBoundingClientRect().width,
  );
  expect(barFraction).toBeCloseTo(240 / 640, 2);
  const infoButton = overview(preview).getByRole("button", {
    name: "About the interrupted upload",
  });
  await infoButton.press("Enter");
  const hint = preview.getByRole("dialog", {
    name: "About the interrupted upload",
  });
  await expect(hint).toBeInViewport({ ratio: 1 });
  await expect(hint).toContainText("Your files stay available on this device.");
  await expect(explanation).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("upload-interrupted-info-narrow.png"),
  });
  await preview.keyboard.press("Escape");
  await expect(infoButton).toBeFocused();
  await expect(explanation).not.toBeVisible();
  await expect(progress).toHaveAttribute("aria-valuenow", "240");

  await selectOption(
    page.getByRole("combobox", { name: "Sync state" }),
    "sending",
  );
  await expect(
    overview(preview).getByRole("heading", { name: "Uploading", exact: true }),
  ).toBeVisible();
  await expect(infoButton).toHaveCount(0);
  await expect(progress).toHaveAttribute(
    "aria-valuenow",
    /^(320|400|480|560)$/,
  );
  await preview.screenshot({
    path: info.outputPath("upload-resumed-narrow.png"),
  });
  await expectSyncStatus(preview, "private@example.com");
  await expect(progress).toHaveCount(0);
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
  await setupAccount(setup, "new@example.com").click();
  await expect(setup).toHaveAccessibleName("Save a recovery key");
  await expect(
    setup.getByText(
      /All data synced for this workspace is end-to-end encrypted/,
    ),
  ).toBeVisible();
  await expect(
    setup.getByText(/you’ll need this key to recover the online copy/),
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
  const status = overview(preview);
  await expect(
    status.getByRole("heading", { name: "Uploading", exact: true }),
  ).toBeVisible();
  await expect(
    status.getByText("new@example.com", { exact: true }),
  ).toBeVisible();
  await expect(status).not.toContainText("Encrypted online copy");
  await expect(
    preview.getByRole("button", { name: "Delete online copy" }),
  ).toHaveCount(0);
  await expect(
    status.getByRole("button", { name: "About the recovery key" }),
  ).toHaveCount(0);
  await expect(status.locator("time")).toHaveCount(0);
  await expect(
    status.getByRole("button", { name: "Review device requests" }),
  ).toHaveCount(0);
  await expect(
    overview(preview).getByRole("progressbar", { name: "Upload progress" }),
  ).toHaveAttribute("aria-valuemax", "640");
  await expectSyncStatus(preview, "new@example.com");
  await expect(
    status.getByRole("button", { name: "About the recovery key" }),
  ).toBeVisible();
  await expect(status.locator("time")).toBeVisible();
  await expect(
    status.getByRole("button", { name: "Review device requests" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Start on another device" }).click();
  await bring(preview).click();
  await signIn(preview, "new@example.com");
  await preview.getByRole("button", { name: "Open Field notes" }).click();
  await preview
    .getByRole("button", { name: "Approve on another device" })
    .click();
  const waiting = preview
    .getByRole("status")
    .filter({ hasText: "Waiting for approval" });
  await expect(waiting).toBeVisible();
  const mark = waiting.locator("svg");
  await expect(mark).toHaveAttribute("aria-hidden", "true");
  await preview.emulateMedia({ reducedMotion: "no-preference" });
  await expect(mark.locator(".rest")).not.toHaveCSS("animation-name", "none");
  const cancel = preview.getByRole("button", { name: "Cancel request" });
  await cancel.focus();
  await preview.emulateMedia({ reducedMotion: "reduce" });
  await expect(mark.locator(".rest")).toHaveCSS("animation-name", "none");
  await expect(waiting).toHaveText("Waiting for approval");
  await expect(cancel).toBeFocused();
  await preview.emulateMedia({ reducedMotion: "no-preference" });
  await expect(mark.locator(".rest")).not.toHaveCSS("animation-name", "none");
  await expect(preview.locator(".pairing-code")).not.toBeVisible();
  await preview.screenshot({ path: info.outputPath("request-sent.png") });
  const showApproval = page.getByRole("button", {
    name: "View approval device",
  });
  await showApproval.click();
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
  const code = await approval.locator(".pairing-code").textContent();
  await expect(approval.locator(".situate-loading")).toHaveCount(0);
  await page.getByRole("button", { name: "View requesting device" }).click();
  await expect(
    preview.locator(".pairing-code").filter({ visible: true }),
  ).toHaveText(code!);
  await preview
    .getByRole("button", { name: "Codes match", exact: true })
    .click();
  await expect(
    preview
      .getByRole("status")
      .filter({ hasText: "Waiting for confirmation on" }),
  ).toBeVisible();
  await expect(
    preview.getByRole("button", { name: "Cancel request" }),
  ).toBeEnabled();
  await preview.screenshot({ path: info.outputPath("requester-waiting.png") });
  await showApproval.click();
  await expect(approval).toBeVisible();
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
  await page.getByRole("button", { name: "View approval device" }).click();
  const firstCode = await deviceCode.textContent();
  await page.getByRole("button", { name: "View requesting device" }).click();
  await page.getByRole("button", { name: "Expire request" }).click();
  await preview
    .getByRole("dialog", { name: "Device request expired" })
    .getByRole("button", { name: "Dismiss" })
    .click();
  await expect(request).toBeFocused();
  await request.click();
  await page.getByRole("button", { name: "View approval device" }).click();
  await page.getByRole("button", { name: "View requesting device" }).click();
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
  const approval = preview.getByRole("dialog", {
    name: "Approve device access",
  });
  const waiting = approval.getByRole("status");
  await expect(waiting).toHaveText(
    "Waiting for confirmation on Studio laptop.",
  );
  await expect(approval.getByRole("heading")).toBeFocused();
  await expect(
    approval.getByRole("button", { name: "Don’t approve" }),
  ).toBeEnabled();
  await preview.emulateMedia({ reducedMotion: "no-preference" });
  await expect(waiting.locator("svg .rest")).not.toHaveCSS(
    "animation-name",
    "none",
  );
  await preview.screenshot({ path: info.outputPath("approver-waiting.png") });
  await page.getByRole("button", { name: "View requesting device" }).click();
  await preview
    .getByRole("button", { name: "Codes match", exact: true })
    .click();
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

test("a short sync shows closing feedback without asking for a decision", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-offline", "windows");
  await preview.setViewportSize({ width: 640, height: 480 });
  await preview.emulateMedia({ reducedMotion: "reduce" });
  const navigation = preview.getByRole("button", {
    name: "Workspace navigation: Field notes",
  });
  const workspaceMenu = preview.getByRole("button", {
    name: "Workspace menu",
    exact: true,
  });
  const closeWorkspace = preview.getByRole("menuitem", {
    name: "Close workspace",
    exact: true,
  });
  const checking = preview
    .getByRole("status")
    .filter({ hasText: "Getting your workspace ready to close…" });
  await navigation.click();
  await workspaceMenu.click();
  await closeWorkspace.click();
  await expect(checking).toBeFocused();
  await preview.keyboard.press("Escape");
  await expect(navigation).toBeFocused();
  await expect(checking).toHaveCount(0);

  await navigation.click();
  await workspaceMenu.click();
  await selectOption(
    page.getByRole("combobox", { name: "Sync state" }),
    "sending",
  );
  await closeWorkspace.click();
  await expect(checking).toBeVisible();
  await expect(checking.locator("svg")).toHaveCSS("animation-name", "none");
  await expect(preview.getByRole("dialog")).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("closing-reduced-motion.png"),
  });
  await expect(
    preview.getByRole("button", { name: /Bring a workspace from sync/ }),
  ).toBeVisible();
  await expect(checking).toHaveCount(0);
  await expect(preview.getByRole("dialog")).toHaveCount(0);
});

test("offline and blocked sync can be cancelled or closed without losing local work", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-offline");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await preview.emulateMedia({ reducedMotion: "no-preference" });
  await expect(
    syncIndicator(preview, "Offline · Changes pending"),
  ).toBeVisible();
  const workspaceMenu = preview.getByRole("button", {
    name: "Workspace menu",
    exact: true,
  });
  await workspaceMenu.click();
  await preview
    .getByRole("menuitem", { name: "Close workspace", exact: true })
    .click();
  const checking = preview
    .getByRole("status")
    .filter({ hasText: "Getting your workspace ready to close…" });
  await expect(checking).toBeFocused();
  await expect(checking.locator("svg")).toHaveCSS(
    "animation-name",
    /^sync-close-activity/,
  );
  await expect(preview.getByRole("dialog")).toHaveCount(0);
  await preview.screenshot({ path: info.outputPath("closing-checking.png") });
  const close = preview.getByRole("dialog", {
    name: "Some changes haven’t synced yet",
  });
  await expect(close).toBeVisible();
  await expect(checking).toHaveCount(0);
  await expect(close).toHaveAccessibleDescription(
    /You’re offline.*your changes stay on this device/,
  );
  await expect(close.locator(".sync-close-activity")).toHaveCount(0);
  await preview.screenshot({ path: info.outputPath("close-offline.png") });
  await close.getByRole("button", { name: "Keep waiting" }).click();
  const waiting = preview.getByRole("dialog", {
    name: "Closing when sync is done",
  });
  const keepOpen = waiting.getByRole("button", { name: "Keep open" });
  await expect(keepOpen).toBeFocused();
  await expect(waiting.getByRole("status")).toContainText("You’re offline");
  const state = page.getByRole("combobox", { name: "Sync state" });
  await selectOption(state, "sending");
  await expect(waiting.getByRole("status")).toContainText(
    "still syncing your changes in Field notes",
  );
  await expect(waiting.locator(".sync-close-activity")).toHaveCSS(
    "animation-name",
    /^sync-close-activity/,
  );
  await preview.screenshot({
    path: info.outputPath("close-waiting-for-sync.png"),
  });
  await keepOpen.click();
  await expect(workspaceMenu).toBeFocused();
  await expect(syncIndicator(preview, "Up to date")).toBeVisible();
  await selectOption(state, "limit");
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

test("sync stays paused until every conflict is reviewed and applied", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-conflict");
  await preview.setViewportSize({ width: 1280, height: 750 });
  const indicator = syncIndicator(preview, "Sync conflict");
  await indicator.click();
  const list = preview.getByRole("region", { name: "Sync conflicts" });
  await expect(list.getByRole("listitem")).toHaveCount(3);
  await preview.screenshot({
    path: info.outputPath("sync-conflicts-list.png"),
  });

  const note = list.getByRole("button", {
    name: "Compare versions of Weekend plan.md",
  });
  const noteReview = preview.getByRole("dialog", { name: "Weekend plan.md" });
  await note.click();
  await expect(noteReview.getByRole("heading")).toBeFocused();
  const apply = noteReview.getByRole("button", { name: "Apply choice" });
  await expect(apply).toBeDisabled();
  const localCard = noteReview.getByRole("columnheader", {
    name: /This device/,
  });
  const remoteCard = noteReview.getByRole("columnheader", {
    name: /Other device/,
  });
  await expect(noteReview.getByRole("cell", { name: /10:00/ })).toBeVisible();
  await expect(noteReview.getByRole("cell", { name: /11:00/ })).toBeVisible();
  const local = localCard.getByRole("radio", {
    name: "Keep this device’s version",
  });
  const remote = remoteCard.getByRole("radio", {
    name: "Keep the other device’s version",
  });
  await noteReview
    .locator("td[data-side=local]")
    .getByText("Bring a water bottle.", { exact: true })
    .click();
  await expect(local).toBeChecked();
  await expect(localCard).toHaveClass(/selected-version/);
  await expect(apply).toBeEnabled();
  await remoteCard.getByText("Other device", { exact: true }).click();
  await expect(remote).toBeChecked();
  await expect(remoteCard).toHaveClass(/selected-version/);
  await remote.press("ArrowLeft");
  await expect(local).toBeChecked();
  await expect(localCard).toHaveClass(/selected-version/);
  await expect(remoteCard).not.toHaveClass(/selected-version/);
  await preview.screenshot({ path: info.outputPath("compare-sync-text.png") });
  await noteReview.getByRole("button", { name: "Decide later" }).click();
  await expect(note).toBeFocused();
  await expect(list.getByRole("listitem")).toHaveCount(3);
  await note.click();
  await remote.check();
  await page.getByRole("button", { name: "Change incoming note" }).click();
  await expect(noteReview.getByRole("cell", { name: /12:00/ })).toBeVisible();
  await expect(noteReview.getByRole("status")).toContainText("changed");
  await expect(remote).not.toBeChecked();
  await expect(apply).toBeDisabled();

  await preview.setViewportSize({ width: 600, height: 500 });
  await expect(noteReview).toBeInViewport({ ratio: 1 });
  await expect(apply).toBeInViewport({ ratio: 1 });
  await preview.screenshot({
    path: info.outputPath("compare-sync-text-updated-narrow.png"),
  });
  await remote.scrollIntoViewIfNeeded();
  await expect(remote).toBeInViewport({ ratio: 1 });
  await expect(apply).toBeInViewport({ ratio: 1 });
  await selectOption(
    page.getByRole("combobox", { name: "Next conflict resolution" }),
    "fail",
  );
  await remote.check();
  await apply.click();
  const failed = preview.getByRole("dialog", {
    name: "Couldn’t apply your choice",
  });
  await expect(failed).toBeVisible();
  await failed.getByRole("button", { name: "Dismiss" }).click();
  await expect(apply).toBeFocused();
  await expect(remote).toBeChecked();
  await apply.click();
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await expect(list.getByRole("heading")).toBeFocused();

  await list
    .getByRole("button", { name: "Compare versions of Field photos.zip" })
    .click();
  const archive = preview.getByRole("dialog", { name: "Field photos.zip" });
  await expect(
    archive.getByText(/Field photos \(other device\).zip/),
  ).toBeVisible();
  await archive.getByRole("radio", { name: "Keep both files" }).check();
  await preview.screenshot({
    path: info.outputPath("compare-sync-binary-narrow.png"),
  });
  await archive.getByRole("button", { name: "Apply choice" }).click();
  await expect(list.getByRole("listitem")).toHaveCount(1);

  await list
    .getByRole("button", { name: "Compare versions of Reading list" })
    .click();
  const plugin = preview.getByRole("dialog", { name: "Reading list" });
  await expect(plugin.getByText(/won’t activate the plugin/)).toBeVisible();
  await plugin
    .getByRole("radio", { name: "Keep this device’s version" })
    .check();
  await preview.screenshot({
    path: info.outputPath("compare-sync-plugin-narrow.png"),
  });
  await plugin.getByRole("button", { name: "Apply choice" }).click();
  const resolved = preview.getByRole("region", {
    name: "All conflicts resolved",
  });
  await expect(resolved.getByRole("status")).toHaveText(
    "Situate is syncing your changes.",
  );
  await expect(resolved.getByRole("status")).toHaveText(
    "Your changes are up to date.",
  );
  await preview.screenshot({
    path: info.outputPath("sync-conflicts-resolved.png"),
  });
});

test("long note comparison folds context, stays aligned and navigates between changes", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-long-conflict");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await syncIndicator(preview, "Sync conflict").click();
  const compare = preview.getByRole("button", {
    name: "Compare versions of Community garden handbook.md",
  });
  await compare.click();
  const review = preview.getByRole("dialog", {
    name: "Community garden handbook.md",
  });
  const view = review.getByRole("region", { name: "Compare versions" });
  const local = view.locator("td[data-side=local]");
  const remote = view.locator("td[data-side=remote]");
  const firstLocal = local.getByText("Open the gate at 09:00 on Sundays.");
  const firstRemote = remote.getByText("Open the gate at 10:00 on Sundays.");
  const secondLocal = local.getByText(
    "Water the seedling trays on Wednesdays.",
  );
  const secondRemote = remote.getByText(
    "Water the seedling trays on Tuesdays and Fridays.",
  );
  const third = remote.getByText("Turn the second compost bay in early May.");
  const apply = review.getByRole("button", { name: "Apply choice" });
  const previous = review.getByRole("button", { name: "Previous change" });
  const next = review.getByRole("button", { name: "Next change" });
  const position = review.getByRole("status");
  await expect(position).toHaveText("Change 1 of 3");
  await expect(previous).toHaveAttribute("aria-disabled", "true");
  await expect(firstLocal).toBeInViewport({ ratio: 1 });
  await expect(firstRemote).toBeInViewport({ ratio: 1 });
  await expect(apply).toBeDisabled();
  await preview.screenshot({
    path: info.outputPath("compare-long-sync-note.png"),
  });

  const fold = view
    .getByRole("button", { name: /Show \d+ unchanged lines/ })
    .nth(1);
  const hiddenContext = "### Bed 12 · Spring";
  await expect(view.getByText(hiddenContext, { exact: true })).toHaveCount(0);
  await fold.press("Enter");
  const collapse = view.getByRole("button", {
    name: /Hide \d+ unchanged lines/,
  });
  await expect(collapse).toHaveAttribute("aria-expanded", "true");
  await expect(collapse).toBeFocused();
  await expect(local.getByText(hiddenContext, { exact: true })).toHaveCount(1);
  await expect(remote.getByText(hiddenContext, { exact: true })).toHaveCount(1);
  await expect(apply).toBeDisabled();
  await preview.screenshot({
    path: info.outputPath("compare-long-sync-note-expanded-context.png"),
  });
  await collapse.press("Enter");
  await expect(view.getByText(hiddenContext, { exact: true })).toHaveCount(0);
  await next.press("Enter");
  await expect(position).toHaveText("Change 2 of 3");
  await expect(secondLocal).toBeInViewport({ ratio: 1 });
  await expect(secondRemote).toBeInViewport({ ratio: 1 });
  await expect(
    view.getByText(
      "Check the trays by the shed separately; they dry faster than the beds.",
    ),
  ).toHaveCount(1);

  const getScroll = () => view.evaluate((element) => element.scrollTop);
  const beforeScroll = await getScroll();
  const bounds = (await view.boundingBox())!;
  const wheelY = bounds.y + bounds.height * 0.6;
  await preview.mouse.move(bounds.x + bounds.width * 0.75, wheelY);
  await preview.mouse.wheel(0, 40);
  await expect.poll(getScroll).toBe(beforeScroll + 40);
  await preview.mouse.move(bounds.x + bounds.width * 0.25, wheelY);
  await preview.mouse.wheel(0, -40);
  await expect.poll(getScroll).toBe(beforeScroll);
  await expect(position).toHaveText("Change 2 of 3");
  await expect(apply).toBeDisabled();

  await next.press("Enter");
  await expect(position).toHaveText("Change 3 of 3");
  await expect(third).toBeInViewport({ ratio: 1 });
  await expect(next).toHaveAttribute("aria-disabled", "true");
  await expect(next).toBeFocused();
  await previous.click();
  await expect(position).toHaveText("Change 2 of 3");

  await secondRemote.click();
  const keepRemote = review.getByRole("radio", {
    name: "Keep the other device’s version",
  });
  await expect(keepRemote).toBeChecked();
  const compactWidth = (await review.boundingBox())!.width;
  const compactHeight = (await view.boundingBox())!.height;
  await review
    .getByRole("button", { name: "Expand comparison" })
    .press("Enter");
  const restore = review.getByRole("button", {
    name: "Restore comparison size",
  });
  await expect(restore).toBeFocused();
  expect((await review.boundingBox())!.width).toBeGreaterThan(compactWidth);
  expect((await view.boundingBox())!.height).toBeGreaterThan(compactHeight);
  await expect(position).toHaveText("Change 2 of 3");
  await expect(secondRemote).toBeInViewport({ ratio: 1 });
  await expect(keepRemote).toBeChecked();
  await preview.screenshot({
    path: info.outputPath("compare-long-sync-note-wide.png"),
  });
  await restore.click();
  expect((await review.boundingBox())!.width).toBe(compactWidth);
  await expect(secondRemote).toBeInViewport({ ratio: 1 });

  await preview.setViewportSize({ width: 600, height: 500 });
  await previous.click();
  await next.click();
  const aligned = await secondLocal.evaluate(
    (cell) =>
      cell.getBoundingClientRect().top ===
      cell.nextElementSibling?.getBoundingClientRect().top,
  );
  expect(aligned).toBe(true);
  await expect(apply).toBeInViewport({ ratio: 1 });
  await expect(keepRemote).toBeChecked();
  await preview.screenshot({
    path: info.outputPath("compare-long-sync-note-narrow.png"),
  });
  await review.getByRole("button", { name: "Decide later" }).click();
  await expect(compare).toBeFocused();
});

test("the expanded comparison keeps both versions and actions visible in a narrow Windows preview", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-long-conflict", "windows");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await syncIndicator(preview, "Sync conflict").click();
  await preview
    .getByRole("button", {
      name: "Compare versions of Community garden handbook.md",
    })
    .click();
  await preview.setViewportSize({ width: 640, height: 480 });
  const review = preview.getByRole("dialog", {
    name: "Community garden handbook.md",
  });
  await review.getByRole("button", { name: "Expand comparison" }).click();
  await review.getByRole("button", { name: "Next change" }).click();
  await expect(review.getByRole("status")).toHaveText("Change 2 of 3");
  await expect(
    review.getByRole("radio", { name: "Keep this device’s version" }),
  ).toBeInViewport({ ratio: 1 });
  await expect(
    review.getByRole("radio", { name: "Keep the other device’s version" }),
  ).toBeInViewport({ ratio: 1 });
  await expect(
    review.getByRole("button", { name: "Apply choice" }),
  ).toBeInViewport({ ratio: 1 });
  await preview.screenshot({
    path: info.outputPath("compare-long-sync-note-windows.png"),
  });
  await review
    .getByRole("button", { name: "Restore comparison size" })
    .press("Escape");
  await expect(review).toHaveCount(0);
});

test("key replacement requires confirmation that the displayed recovery key was saved", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1280, height: 750 });
  const replace = preview.getByRole("button", {
    name: "Replace recovery key",
    exact: true,
  });
  const keyDialog = preview.getByRole("dialog", {
    name: "Save a recovery key",
  });
  await replace.click();
  await expect(
    keyDialog.getByText("Field notes", { exact: true }),
  ).toBeVisible();
  await expect(
    keyDialog.getByText(/Once Situate confirms the replacement/),
  ).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("replace-workspace-key.png"),
  });

  await expect(
    keyDialog.getByText("SITUATE-DEMO-0010", { exact: true }),
  ).toBeVisible();
  await expect(keyDialog.getByRole("button", { name: /PDF/ })).toHaveCount(0);
  const saved = keyDialog.getByRole("checkbox", {
    name: "I saved this recovery key",
  });
  await expect(saved).not.toBeChecked();
  await keyDialog
    .getByRole("button", { name: "Replace recovery key", exact: true })
    .click();
  await expect(keyDialog).toBeVisible();
  await expect(saved).toBeFocused();
  await keyDialog.getByRole("button", { name: "Cancel" }).click();
  await expect(replace).toBeFocused();

  await replace.click();
  const outcome = page.getByRole("combobox", {
    name: "Next recovery key result",
  });
  await selectOption(outcome, "failed");
  await keyDialog.getByRole("checkbox").check();
  await keyDialog
    .getByRole("button", { name: "Replace recovery key", exact: true })
    .click();
  const failed = preview.getByRole("dialog", {
    name: "Recovery key wasn’t replaced",
  });
  await expect(failed).toContainText("Your previous recovery key still works.");
  await failed.getByRole("button", { name: "Close" }).click();
  await expect(replace).toBeFocused();

  await replace.click();
  await selectOption(outcome, "unconfirmed");
  await keyDialog.getByRole("checkbox").check();
  await keyDialog
    .getByRole("button", { name: "Replace recovery key", exact: true })
    .click();
  const unconfirmed = preview.getByRole("dialog", {
    name: "Couldn’t confirm the new recovery key",
  });
  await expect(unconfirmed).toContainText("Keep copies of both keys");
  await expect(keyDialog).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("key-replacement-unconfirmed.png"),
  });
  await unconfirmed.getByRole("button", { name: "Close" }).click();
  const check = preview.getByRole("button", {
    name: "Check recovery key status",
  });
  await expect(check).toBeFocused();
  await expect(replace).toHaveCount(0);

  const history = preview.getByRole("group", { name: "Pane history" });
  await history.getByRole("button", { name: "Back in this pane" }).click();
  await history.getByRole("button", { name: "Forward in this pane" }).click();
  await expect(check).toBeVisible();
  await check.click();
  await expect(
    preview.getByRole("status").filter({
      hasText: "Recovery key replaced. The previous key no longer works.",
    }),
  ).toBeVisible();
  await expect(keyDialog).toHaveCount(0);
  await expect(replace).toBeVisible();
});

test("key replacement and local stop remain workspace actions", async ({
  page,
}) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1180, height: 750 });
  await expect(
    preview.getByRole("button", { name: /Remove access/ }),
  ).toHaveCount(0);
  await preview.getByRole("button", { name: "Replace recovery key" }).click();
  const key = preview.getByRole("dialog", { name: "Save a recovery key" });
  await expect(
    key.getByText(
      /Once Situate confirms the replacement, the previous key won’t work/,
    ),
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
    preview.getByText("Sync is off on this device", { exact: true }),
  ).toBeVisible();
  await preview
    .getByRole("button", { name: "Connect to an existing online copy" })
    .click();
  const reconnect = preview.getByRole("dialog");
  await setupAccount(reconnect, "private@example.com").click();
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

test("stopping sync while offline keeps this workspace and its pending changes local", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-working-offline");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await syncIndicator(preview, "Offline · Changes pending").click();
  await preview
    .getByRole("menuitem", { name: "Synchronization settings" })
    .click();
  const stop = preview.getByRole("button", {
    name: "Stop syncing on this device",
  });
  await stop.click();
  const confirm = preview.getByRole("dialog", {
    name: "Stop syncing on this device?",
  });
  await expect(confirm).toContainText("Field notes");
  await expect(confirm).toContainText("other devices can keep syncing");
  await expect(confirm).toContainText(
    "Changes that haven’t synced stay only on this device.",
  );
  await preview.screenshot({
    path: info.outputPath("stop-sync-with-pending-changes.png"),
  });
  await confirm.press("Escape");
  await expect(stop).toBeFocused();
  await expectSyncStatus(
    preview,
    "private@example.com",
    "Offline · Changes pending",
  );
  await stop.click();
  await confirm
    .getByRole("button", { name: "Stop syncing", exact: true })
    .click();
  await expect(overview(preview).getByRole("heading")).toHaveText(
    "Sync is off on this device",
  );
  await expect(
    preview.getByRole("button", { name: "Connect to an existing online copy" }),
  ).toBeVisible();
});

test("deleting from the workspace chooser offers a download and requires verification and confirmation", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "sync-no-open-workspace-two-accounts",
    "windows",
  );
  await preview.setViewportSize({ width: 640, height: 520 });
  await applicationActions(preview).click();
  await preview.getByRole("menuitem", { name: "Synchronization" }).click();
  await selectOption(account(preview), "private@example.com");
  const garden = preview.getByRole("button", {
    name: "Manage Garden journal",
  });
  await garden.click();
  const remove = preview.getByRole("button", {
    name: "Delete online copy",
    exact: true,
  });
  const confirm = preview.getByRole("dialog", { name: "Delete online copy?" });
  await remove.click();
  await expect(confirm).toContainText("Garden journal");
  await expect(confirm).toContainText(
    "Local files and changes that haven’t synced stay on their devices.",
  );
  await preview.screenshot({
    path: info.outputPath("delete-synced-copy-windows.png"),
  });
  await confirm.getByRole("button", { name: "Download a copy first" }).click();
  await expect(
    preview.getByRole("heading", { name: "Unlock this workspace" }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Back", exact: true }).click();
  await expect(
    preview.getByRole("heading", { name: "Garden journal" }),
  ).toBeVisible();

  const proceed = confirm.getByRole("button", {
    name: "Continue to verification",
  });
  const verification = preview.getByRole("dialog", {
    name: "Verify online copy deletion",
  });
  const emailCode = verification.getByRole("textbox", { name: "Email code" });
  const verify = verification.getByRole("button", { name: "Verify code" });
  const exampleCode = page
    .getByText("Example online copy deletion code:")
    .locator("code");
  const outcome = page.getByRole("combobox", {
    name: "Next management result",
  });
  await remove.click();
  await expect(outcome).toHaveCount(0);
  await proceed.click();
  await expect(verification).toContainText("Garden journal");
  await expect(verification).toContainText("private@example.com");
  await emailCode.fill("123456");
  await verify.click();
  await expect(emailCode).toHaveAttribute("aria-invalid", "true");
  await expect(outcome).toHaveCount(0);
  await expect(exampleCode).toHaveText(/^\d{6}$/);
  const firstCode = await exampleCode.innerText();
  await emailCode.fill(firstCode);
  await verify.click();
  await expect(confirm).toContainText("Garden journal");
  await selectOption(outcome, "unconfirmed");
  await confirm.getByRole("button", { name: "Delete online copy" }).click();
  const issue = preview.getByRole("dialog", {
    name: "Couldn’t confirm deletion",
  });
  await expect(issue).toContainText("Garden journal");
  await issue.getByRole("button", { name: "Close" }).click();
  await expect(remove).toBeFocused();
  await remove.click();
  await proceed.click();
  await expect(exampleCode).toHaveText(/^\d{6}$/);
  await expect(exampleCode).not.toHaveText(firstCode);
  await emailCode.fill(await exampleCode.innerText());
  await verify.click();
  await confirm.getByRole("button", { name: "Delete online copy" }).click();
  await expect(garden).toHaveCount(0);
  await expect(
    preview.getByRole("button", { name: "Manage Field notes" }),
  ).toBeVisible();
});

test("deleting from workspace settings keeps the open workspace and allows cancellation after verification", async ({
  page,
}) => {
  const preview = await open(page, "sync-working-offline");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await syncIndicator(preview, "Offline · Changes pending").click();
  await preview
    .getByRole("menuitem", { name: "Synchronization settings" })
    .click();
  const remove = preview.getByRole("button", {
    name: "Delete online copy",
    exact: true,
  });
  const confirm = preview.getByRole("dialog", { name: "Delete online copy?" });
  const verification = preview.getByRole("dialog", {
    name: "Verify online copy deletion",
  });
  const exampleCode = page
    .getByText("Example online copy deletion code:")
    .locator("code");
  const start = async () => {
    await remove.click();
    await expect(confirm).toContainText("Field notes");
    await expect(
      confirm.getByRole("button", { name: "Download a copy first" }),
    ).toHaveCount(0);
    await confirm
      .getByRole("button", { name: "Continue to verification" })
      .click();
  };
  const verify = async () => {
    await expect(exampleCode).toHaveText(/^\d{6}$/);
    const code = await exampleCode.innerText();
    await verification.getByRole("textbox", { name: "Email code" }).fill(code);
    await verification.getByRole("button", { name: "Verify code" }).click();
  };
  await start();
  await verification.press("Escape");
  await expect(remove).toBeFocused();
  await start();
  await verify();
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(remove).toBeFocused();
  await expectSyncStatus(
    preview,
    "private@example.com",
    "Offline · Changes pending",
  );

  await start();
  await verify();
  await confirm.getByRole("button", { name: "Delete online copy" }).click();
  await expect(overview(preview).getByRole("heading")).toHaveText(
    "Sync is off on this device",
  );
  await expect(
    preview.getByRole("button", { name: "Connect to an existing online copy" }),
  ).toBeVisible();
});

test("upload progress keeps the online copy deletion code field focused", async ({
  page,
}) => {
  const preview = await open(page, "sync-working-upload-interrupted");
  await preview.setViewportSize({ width: 1280, height: 750 });
  await syncIndicator(preview, "Upload interrupted").click();
  await preview
    .getByRole("menuitem", { name: "Synchronization settings" })
    .click();
  const progress = overview(preview).getByRole("progressbar", {
    name: "Upload progress",
    includeHidden: true,
  });
  await expect(progress).toHaveAttribute("aria-valuenow", "240");
  await preview.getByRole("button", { name: "Delete online copy" }).click();
  const confirm = preview.getByRole("dialog", { name: "Delete online copy?" });
  await confirm
    .getByRole("button", { name: "Continue to verification" })
    .click();
  const verification = preview.getByRole("dialog", {
    name: "Verify online copy deletion",
  });
  await expect(verification.getByRole("heading")).toBeFocused();
  const code = await page
    .getByText("Example online copy deletion code:")
    .locator("code")
    .innerText();
  const field = verification.getByRole("textbox", { name: "Email code" });
  await field.fill(code.slice(0, 3));
  await expect(field).toBeFocused();

  await selectOption(
    page.getByRole("combobox", { name: "Sync state" }),
    "sending",
  );
  await expect(progress).toHaveAttribute(
    "aria-valuenow",
    /^(320|400|480|560)$/,
  );
  await expect(field).toBeFocused();
  await expect(field).toHaveValue(code.slice(0, 3));
  await preview.keyboard.type(code.slice(3));
  await expect(field).toHaveValue(code);
  await verification.getByRole("button", { name: "Verify code" }).click();
  await expect(confirm.getByRole("heading")).toBeFocused();
});

test("account deletion requires a code and a final confirmation", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await preview.setViewportSize({ width: 920, height: 700 });
  await applicationActions(preview).click();
  await preview.getByRole("menuitem", { name: "Synchronization" }).click();
  await selectOption(account(preview), "private@example.com");
  await preview.getByRole("button", { name: "Manage account" }).click();
  const deleteAccount = () =>
    chooseAccountAction(preview, "private@example.com", "Delete account");
  const confirm = preview.getByRole("dialog", {
    name: "Delete Situate account?",
  });
  const proceed = confirm.getByRole("button", {
    name: "Continue to verification",
  });
  const emailCode = preview.getByRole("textbox", { name: "Email code" });
  const verify = preview.getByRole("button", { name: "Verify code" });
  await deleteAccount();
  await expect(confirm.getByText("Field notes", { exact: true })).toBeVisible();
  await expect(
    confirm.getByText("Garden journal", { exact: true }),
  ).toBeVisible();
  await expect(confirm.getByText("Reading room", { exact: true })).toHaveCount(
    0,
  );
  await proceed.click();
  await emailCode.fill("000000");
  await verify.click();
  await expect(emailCode).toHaveAttribute("aria-invalid", "true");
  await emailCode.fill("123456");
  await verify.click();
  await expect(
    confirm.getByRole("button", { name: "Delete account", exact: true }),
  ).toBeVisible();
  await expect(emailCode).toHaveCount(0);
  await preview.screenshot({
    path: info.outputPath("delete-account-confirmed-address.png"),
  });
  await confirm.getByRole("button", { name: "Cancel" }).click();

  await deleteAccount();
  await proceed.click();
  await emailCode.fill("123456");
  await verify.click();
  await selectOption(
    page.getByRole("combobox", { name: "Next management result" }),
    "unconfirmed",
  );
  await confirm.getByRole("button", { name: "Delete account" }).click();
  const issue = preview.getByRole("dialog", {
    name: "Couldn’t confirm deletion",
  });
  await expect(issue).toContainText("private@example.com");
  await issue.getByRole("button", { name: "Close" }).click();
  await expect(
    preview.getByRole("region", { name: "Situate account" }),
  ).toBeVisible();

  await deleteAccount();
  await proceed.click();
  await emailCode.fill("123456");
  await verify.click();
  await confirm.getByRole("button", { name: "Delete account" }).click();
  await selectOption(account(preview), "work@example.com");
  await expect(
    preview.getByRole("button", { name: "Manage Reading room" }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Back to workspaces" }).click();
  await expect(preview.getByText("Field notes", { exact: true })).toBeVisible();
});

test("bringing a workspace never offers to restart synchronization from a local copy", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "sync-no-open-workspace-two-accounts",
    "windows",
  );
  await preview.setViewportSize({ width: 640, height: 520 });
  await bring(preview).click();
  await selectOption(account(preview), "private@example.com");
  const help = preview.getByRole("button", {
    name: "Can’t unlock this workspace?",
  });
  const back = preview.getByRole("button", { name: "Back", exact: true });
  for (const workspace of ["Garden journal", "Field notes"]) {
    await preview.getByRole("button", { name: "Open " + workspace }).click();
    await help.click();
    await expect(
      preview.getByText(/This workspace stays locked/),
    ).toBeVisible();
    await expect(
      preview.getByRole("button", { name: "Restart sync from a local copy" }),
    ).toHaveCount(0);
    if (workspace === "Garden journal")
      await preview.screenshot({
        path: info.outputPath("workspace-locked-on-download.png"),
      });
    await back.click();
    await expect(help).toBeFocused();
    await back.click();
  }
});

async function openRestartConfirmation(preview: Page) {
  await preview
    .getByRole("button", { name: "Connect to an existing online copy" })
    .click();
  const dialog = preview.getByRole("dialog");
  await setupAccount(dialog, "private@example.com").click();
  await dialog
    .getByRole("button", { name: "Field notes", exact: true })
    .click();
  await dialog
    .getByRole("button", { name: "Can’t unlock this workspace?" })
    .click();
  await dialog
    .getByRole("button", { name: "Restart sync from a local copy" })
    .click();

  return preview.getByRole("dialog", { name: "Restart synchronization?" });
}

async function uploadRestart(preview: Page) {
  const confirm = await openRestartConfirmation(preview);
  await confirm.getByRole("button", { name: "Continue", exact: true }).click();
  const key = preview.getByRole("dialog", { name: "Save a recovery key" });
  await key
    .getByRole("checkbox", { name: "I saved this recovery key" })
    .check();
  await key.getByRole("button", { name: "Start upload" }).click();
  return preview.getByRole("dialog", { name: "Verify this restart" });
}

test("restarting sync starts in the settings of the open local copy", async ({
  page,
}, info) => {
  const preview = await open(
    page,
    "sync-settings-disconnected-copy",
    "windows",
  );
  await preview.setViewportSize({ width: 640, height: 520 });
  const confirm = await openRestartConfirmation(preview);
  await expect(
    confirm.getByText("/Example/Workspaces/Field notes", { exact: true }),
  ).toBeVisible();
  await expect(confirm.getByRole("heading")).toBeFocused();
  await expect(
    confirm.getByText(
      /Changes that exist only in the old online copy won’t be recovered/,
    ),
  ).toBeVisible();
  await preview.screenshot({
    path: info.outputPath("restart-sync-local-copy-windows.png"),
  });
  const next = confirm.getByRole("button", { name: "Continue", exact: true });
  await next.click();
  const key = preview.getByRole("dialog", { name: "Save a recovery key" });
  const saved = key.getByRole("checkbox", {
    name: "I saved this recovery key",
  });
  await saved.check();
  await key.getByRole("button", { name: "Back", exact: true }).click();
  await next.click();
  await expect(saved).not.toBeChecked();
  await saved.check();
  await key.getByRole("button", { name: "Start upload" }).click();
  const upload = preview.getByRole("dialog", {
    name: "Uploading the new copy",
  });
  await expect(upload.getByRole("progressbar")).toBeVisible();
  await expect(
    upload.getByText(/old online copy stays available/),
  ).toBeVisible();
  const verification = preview.getByRole("dialog", {
    name: "Verify this restart",
  });
  const code = verification.getByLabel("Email code");
  const verify = verification.getByRole("button", { name: "Verify code" });
  await code.fill("123456");
  await verify.click();
  await expect(verification.getByRole("alert")).toHaveText(
    "Check the code and try again.",
  );
  await code.fill("710001");
  await verify.click();
  const replace = preview.getByRole("dialog", {
    name: "Replace the old online copy?",
  });
  await expect(replace.getByRole("heading")).toBeFocused();
  await expect(
    replace.getByText(/Local files on all devices will stay in place/),
  ).toBeVisible();
  await replace.getByRole("button", { name: "Replace online copy" }).click();
  await expectSyncStatus(preview, "private@example.com");
});

for (const stage of ["verification", "replacement"] as const) {
  test(`expired restart ${stage} keeps the old copy active`, async ({
    page,
  }) => {
    const preview = await open(page, "sync-settings-disconnected-copy");
    const issuedAt = Date.UTC(2026, 9, 14, 9, 35);
    await page.clock.setFixedTime(issuedAt);
    await preview.clock.setFixedTime(issuedAt);
    const exampleCode = page
      .locator("p", { hasText: "Example restart verification code:" })
      .locator("code");
    await expect(exampleCode).toHaveCount(0);
    const verification = await uploadRestart(preview);
    await expect(exampleCode).toHaveText("710001");
    if (stage === "verification") {
      await verification
        .getByRole("button", { name: "Cancel", exact: true })
        .click();
      await expect(exampleCode).toHaveCount(0);
      await uploadRestart(preview);
      await expect(exampleCode).toHaveText("710002");
    }
    await expect(
      verification.getByText(/expires after 10 minutes/),
    ).toBeVisible();
    await verification
      .getByLabel("Email code")
      .fill(stage === "verification" ? "710002" : "710001");
    const verify = verification.getByRole("button", { name: "Verify code" });
    let attempt = verify;
    if (stage === "replacement") {
      await verify.click();
      attempt = preview
        .getByRole("dialog", { name: "Replace the old online copy?" })
        .getByRole("button", { name: "Replace online copy" });
      await expect(attempt).toBeVisible();
      await expect(exampleCode).toHaveCount(0);
    }
    await page.clock.setFixedTime(issuedAt + 600_000);
    await preview.clock.setFixedTime(issuedAt + 600_000);
    await expect(exampleCode).toHaveCount(0);
    await attempt.click();
    const error = preview.getByRole("dialog", {
      name: "Restart verification expired",
    });
    await expect(error).toHaveAccessibleDescription(
      /The old online copy is still active/,
    );
    await error.getByRole("button", { name: "Close" }).click();
    const reconnect = preview.getByRole("button", {
      name: "Connect to an existing online copy",
    });
    await expect(reconnect).toBeFocused();
    await reconnect.click();
    const setup = preview.getByRole("dialog");
    await setupAccount(setup, "private@example.com").click();
    await setup
      .getByRole("button", { name: "Field notes", exact: true })
      .click();
    await setup.getByRole("button", { name: "Use recovery key" }).click();
    await setup.getByLabel("Workspace recovery key").fill("SITUATE-DEMO-0001");
    await setup.getByRole("button", { name: "Unlock", exact: true }).click();
    await expect(
      setup.getByRole("button", { name: "Reconnect and open" }),
    ).toBeVisible();
    if (stage === "verification") {
      await setup.getByRole("button", { name: "Close setup" }).click();
      await uploadRestart(preview);
      await expect(exampleCode).toHaveText("710003");
    }
  });
}

test("unlocking a replacement does not reconnect a retained local binding", async ({
  page,
}) => {
  const preview = await open(page, "sync-no-open-workspace-two-accounts");
  await preview.setViewportSize({ width: 1280, height: 800 });
  await bring(preview).click();
  await selectOption(account(preview), "private@example.com");
  await preview.getByRole("button", { name: "Open Field notes" }).click();
  await preview.getByRole("button", { name: "Use recovery key" }).click();
  await preview.getByLabel("Workspace recovery key").fill("SITUATE-DEMO-0001");
  await preview.getByRole("button", { name: "Unlock", exact: true }).click();
  await preview.getByRole("button", { name: /^Save in/ }).click();
  await preview.getByRole("button", { name: "Download and open" }).click();
  await expectSyncIndicatorReady(preview);

  const workspaceMenu = preview.getByRole("button", {
    name: "Workspace menu",
    exact: true,
  });
  const syncSettings = preview
    .getByRole("navigation", { name: "Settings categories" })
    .getByRole("button", { name: "Synchronization" });
  async function openCopySettings(parent: string) {
    await workspaceMenu.click();
    await preview.getByRole("menuitem", { name: "Open workspace…" }).click();
    await preview
      .getByRole("button", { name: `Field notes ${parent}/Field notes` })
      .click();
    await preview
      .getByRole("button", { name: "Settings", exact: true })
      .click();
    await syncSettings.click();
  }
  await openCopySettings("/Example/Workspaces");
  const verify = await uploadRestart(preview);
  await verify.getByLabel("Email code").fill("710001");
  await verify.getByRole("button", { name: "Verify code" }).click();
  await preview.getByRole("button", { name: "Replace online copy" }).click();
  await expectSyncStatus(preview, "private@example.com");

  await openCopySettings("/Example/Selected folder");

  const status = overview(preview);
  await expect(status).toContainText("Your local files are still available");
  await expect(
    status.getByRole("button", { name: "Set up synchronization" }),
  ).toHaveCount(0);
  await status
    .getByRole("button", { name: "Connect to an existing online copy" })
    .click();
  const setup = preview.getByRole("dialog", { name: "Choose an account" });
  await setupAccount(setup, "private@example.com").click();
  await preview
    .getByRole("dialog")
    .getByRole("button", { name: "Field notes", exact: true })
    .click();
  const access = preview.getByRole("dialog", { name: "Reconnect local copy" });
  await access.getByRole("button", { name: "Use recovery key" }).click();
  await access.getByLabel("Workspace recovery key").fill("SITUATE-DEMO-0010");
  await access.getByRole("button", { name: "Unlock", exact: true }).click();
  const error = preview.getByRole("dialog", {
    name: "This copy couldn’t reconnect",
  });
  await expect(error).toHaveAccessibleDescription(
    /Your local files are still available/,
  );
  await error.getByRole("button", { name: "Close" }).click();
  await expect(
    access.getByRole("button", { name: "Reconnect and open" }),
  ).toHaveCount(0);
  await access.getByRole("button", { name: "Close setup" }).click();
  await expect(status).toContainText("Your local files are still available");
});

test("settings categories use the history of the pane they are opened in", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1500, height: 820 });
  await accountCategory(preview).click();
  await preview.getByRole("button", { name: "Pane layout: Settings" }).click();
  await preview
    .getByRole("menuitem", { name: "Add pane to the right", exact: true })
    .click();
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

test("requesting a new code and signing out do not unlink the workspace", async ({
  page,
}, info) => {
  const preview = await open(page, "sync-settings-two-accounts");
  await preview.setViewportSize({ width: 1280, height: 800 });
  await accountCategory(preview).click();
  const accountSettings = preview.getByRole("region", {
    name: "Situate account",
  });
  await expect(
    preview.getByRole("heading", { name: "Situate account" }),
  ).toBeFocused();
  await preview.screenshot({ path: info.outputPath("account-settings.png") });
  await chooseAccountAction(
    preview,
    "private@example.com",
    "Signed-in devices",
  );
  const devices = preview.getByRole("dialog", { name: "Signed-in devices" });
  await expect(devices).toContainText("Home Mac");
  await devices.getByRole("button", { name: "Sign out", exact: true }).click();
  await preview
    .getByRole("dialog", { name: "Sign out on the selected device?" })
    .getByRole("button", { name: "Sign out", exact: true })
    .click();
  await expect(devices.getByRole("status")).toContainText(
    "selected sign-in has ended",
  );
  await expect(devices.getByRole("listitem")).toHaveCount(1);
  await devices.press("Escape");
  await expect(accountActions(preview, "private@example.com")).toBeFocused();
  await expect(
    accountSettings.getByRole("button", { name: /Back/ }),
  ).toHaveCount(0);
  const history = preview.getByRole("group", { name: "Pane history" });
  const back = history.getByRole("button", { name: "Back in this pane" });
  const forward = history.getByRole("button", { name: "Forward in this pane" });
  await back.press("Enter");
  await expect(overview(preview)).toBeVisible();
  await back.click();
  await expect(
    preview.getByRole("region", { name: "Settings", exact: true }),
  ).toHaveCount(0);
  await expect(back).toBeDisabled();
  await forward.click();
  await expect(overview(preview)).toBeVisible();
  await forward.click();
  await expect(accountSettings).toBeVisible();
  await expect(preview.getByRole("dialog")).toHaveCount(0);
  await expect(forward).toBeDisabled();
  await expect(accountSettings.getByRole("listitem")).toHaveText([
    "private@example.com",
    "work@example.com",
  ]);
  await chooseAccountAction(
    preview,
    "private@example.com",
    "Sign in with a new code",
  );
  const request = preview.getByRole("dialog", {
    name: "Sign in with a new code",
  });
  await expect(request).toContainText("private@example.com");
  await request.getByRole("button", { name: "Send code" }).click();
  await request.getByLabel("Email code", { exact: true }).fill("123456");
  await request.getByRole("button", { name: "Verify code" }).click();
  await expect(request).toHaveCount(0);
  const signOut = () =>
    chooseAccountAction(
      preview,
      "private@example.com",
      "Sign out on all devices",
    );
  const confirmSignOut = preview.getByRole("dialog", {
    name: "Sign out on all devices?",
  });
  await signOut();
  await expect(confirmSignOut).toContainText("private@example.com");
  await expect(confirmSignOut).toContainText("Other accounts stay signed in.");
  await preview.screenshot({
    path: info.outputPath("sign-out-everywhere.png"),
  });
  await selectOption(
    page.getByRole("combobox", { name: "Next management result" }),
    "unconfirmed",
  );
  await confirmSignOut
    .getByRole("button", { name: "Sign out on all devices" })
    .click();
  const issue = preview.getByRole("dialog", {
    name: "Couldn’t confirm sign-out",
  });
  await expect(issue).toContainText("private@example.com");
  await issue.getByRole("button", { name: "Close" }).click();
  await expect(accountActions(preview, "private@example.com")).toBeFocused();
  await signOut();
  await confirmSignOut
    .getByRole("button", { name: "Sign out on all devices" })
    .click();
  await expect(accountSettings.getByRole("listitem")).toHaveText(
    "work@example.com",
  );
  await back.click();
  await expect(
    overview(preview).getByRole("heading", { name: "Synchronization paused" }),
  ).toBeVisible();
  await expect(
    overview(preview).getByText("Not signed in to private@example.com.", {
      exact: true,
    }),
  ).toBeVisible();
  await preview.getByRole("button", { name: "Sign in again" }).click();
  const dialog = preview.getByRole("dialog");
  await expect(
    dialog.getByRole("textbox", { name: "Email address" }),
  ).toHaveValue("private@example.com");
  const inboxHelp = dialog.getByRole("button", {
    name: "Can’t access your email?",
  });
  await inboxHelp.click();
  const recovery = preview.getByRole("dialog", {
    name: "Recover account access",
  });
  await expect(recovery).toBeVisible();
  await recovery.getByRole("button", { name: "Done" }).click();
  await expect(inboxHelp).toBeFocused();
  await dialog.getByRole("button", { name: "Send code" }).click();
  await dialog.getByRole("textbox", { name: "Email code" }).fill("123456");
  await dialog.getByRole("button", { name: "Verify code" }).click();
  await expectSyncStatus(preview, "private@example.com");
});
