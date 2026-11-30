import { invoke } from "@tauri-apps/api/core";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ExperimentalSettings from "./ExperimentalSettings.vue";
import type { PluginRuntime, RuntimePlugin } from "../plugins/runtime";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const native = vi.mocked(invoke);
const scope = "garden";
const setup = (
  props: Partial<InstanceType<typeof ExperimentalSettings>["$props"]> = {
    workspaceScope: scope,
  },
) => {
  const view = mount(ExperimentalSettings, {
    props: { connection: "gmail", ...props },
    attachTo: document.body,
  });
  return {
    text: () => view.text(),
    toggle: () => view.get<HTMLInputElement>('[role="switch"]'),
    button: (label: string) =>
      view.findAll("button").find((button) => button.text() === label),
    dialog: () => view.find("dialog"),
    status: () => view.find('[role="status"]'),
  };
};
const installLabel = "Activate Gmail on this device";
const updateLabel = "Update Gmail settings";

function deferred() {
  let resolve!: (value: boolean) => void;
  const promise = new Promise<boolean>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

beforeEach(() => {
  native.mockReset();
  vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false);
});
enableAutoUnmount(afterEach);
afterEach(() => vi.unstubAllGlobals());

it("enables the existing Gmail plugin and activates it only in the open workspace", async () => {
  const saving = deferred();
  const installing = deferred();
  native
    .mockResolvedValueOnce(false)
    .mockReturnValueOnce(saving.promise)
    .mockResolvedValueOnce(false)
    .mockReturnValueOnce(installing.promise);
  const view = setup();
  await flushPromises();
  expect(view.button(installLabel)).toBeUndefined();
  await view.toggle().setValue(true);
  expect(view.toggle().element.checked).toBe(false);
  expect(native).toHaveBeenCalledExactlyOnceWith("gmail_experiment");
  await view.button("Enable Gmail")!.trigger("click");
  expect(native).toHaveBeenLastCalledWith("gmail_experiment", {
    enabled: true,
  });
  expect(view.toggle().element.disabled).toBe(true);
  expect(view.dialog().exists()).toBe(false);

  saving.resolve(true);
  await flushPromises();
  expect(native).toHaveBeenLastCalledWith("gmail_install", {
    scope,
    install: false,
  });
  expect(view.toggle().element.checked).toBe(true);
  expect(document.activeElement).toBe(view.toggle().element);
  const install = view.button(installLabel)!;
  await install.trigger("click");
  expect(install.attributes("disabled")).toBeDefined();
  expect(native).toHaveBeenLastCalledWith("gmail_install", {
    scope,
    install: true,
    update: false,
  });
  installing.resolve(true);
  await flushPromises();
  expect(view.status().text()).toContain("active for this workspace");
  expect(view.button(installLabel)).toBeUndefined();
  expect(view.button(updateLabel)).toBeUndefined();
});

it("keeps the installed connection visible if its settings update fails, then allows another attempt", async () => {
  native
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true)
    .mockRejectedValueOnce(new Error("native.gmail.packageExists"))
    .mockResolvedValueOnce(true);
  const view = setup();
  await flushPromises();
  expect(native.mock.calls).toEqual([
    ["gmail_experiment"],
    ["gmail_install", { scope, install: false }],
    ["gmail_install", { scope, install: false, update: true }],
  ]);
  expect(view.button(installLabel)).toBeUndefined();
  await view.button(updateLabel)!.trigger("click");
  await flushPromises();
  expect(view.dialog().get('[role="alert"]').text()).toContain(
    "No files were replaced.",
  );
  expect(view.status().exists()).toBe(true);
  expect(native).toHaveBeenLastCalledWith("gmail_install", {
    scope,
    install: true,
    update: true,
  });
  await view.dialog().get("button").trigger("click");
  await view.button(updateLabel)!.trigger("click");
  await flushPromises();
  expect(view.dialog().exists()).toBe(false);
  expect(view.status().exists()).toBe(true);
  expect(view.button(updateLabel)).toBeUndefined();
});

it("offers to retry when the device preference cannot be loaded", async () => {
  native
    .mockRejectedValueOnce(new Error("native.gmail.storage"))
    .mockResolvedValueOnce(false);
  const view = setup();
  await flushPromises();
  expect(view.toggle().element.disabled).toBe(true);
  expect(view.dialog().get('[role="alert"]').text()).toContain(
    "Gmail accounts could not be read or saved",
  );
  const retry = view.button("Try again");
  expect(retry).toBeDefined();
  await retry!.trigger("click");
  await flushPromises();
  expect(view.dialog().exists()).toBe(false);
  expect(view.toggle().element.disabled).toBe(false);
  expect(native.mock.calls).toEqual([
    ["gmail_experiment"],
    ["gmail_experiment"],
  ]);
});

it("keeps Gmail enabled if pausing fails and pauses it without changing the installation", async () => {
  native
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(false)
    .mockRejectedValueOnce(new Error("native.gmail.storage"))
    .mockResolvedValueOnce(false);
  const view = setup();
  await flushPromises();
  expect(view.status().exists()).toBe(true);
  expect(view.button(updateLabel)).toBeUndefined();
  await view.toggle().setValue(false);
  await flushPromises();
  expect(view.toggle().element.checked).toBe(true);
  expect(view.dialog().exists()).toBe(true);
  await view.dialog().get("button").trigger("click");
  await view.toggle().setValue(false);
  await flushPromises();
  expect(view.toggle().element.checked).toBe(false);
  expect(view.status().exists()).toBe(false);
  expect(native.mock.calls.slice(3)).toEqual([
    ["gmail_experiment", { enabled: false }],
    ["gmail_experiment", { enabled: false }],
  ]);
});

it("does not look up or offer installation without a workspace", async () => {
  native.mockResolvedValueOnce(true);
  const view = setup({});
  await flushPromises();
  expect(view.toggle().element.checked).toBe(true);
  expect(view.status().exists()).toBe(false);
  expect(view.button(installLabel)).toBeUndefined();
  expect(native).toHaveBeenCalledExactlyOnceWith("gmail_experiment");
});

function googlePlugins(
  ids: readonly [string, string[]?][],
  error: string | null = null,
) {
  const plugins: RuntimePlugin[] = ids.map(([id, dependencies]) => ({
    id,
    enabled: false,
    status: "disabled",
    error: null,
    manifest: {
      id,
      schemaVersion: 3,
      name: id,
      description: "",
      skills: [],
      dependencies,
    },
  }));
  return Promise.resolve({
    ready: Promise.resolve(),
    state: { status: error ? "failed" : "ready", plugins, error },
  } as unknown as PluginRuntime);
}

const switchPlugins = "Switch plugins to Google in chat";
const installGoogle = "Install Google in this workspace";
const updateGoogle = "Update Google settings";

it("offers a migration after enabling Google and scopes the chat to Gmail dependents", async () => {
  const migration = vi
    .fn<(assignment: string) => Promise<void>>()
    .mockRejectedValueOnce("chat.developmentUnavailable")
    .mockResolvedValueOnce(undefined);
  native
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(false);
  const view = setup({
    workspaceScope: scope,
    connection: "google",
    plugins: googlePlugins([
      ["situate-gmail"],
      ["inbox", ["situate-gmail"]],
      ["summary", ["situate-google"]],
    ]),
    onMigrateGmail: migration,
  });
  await flushPromises();
  await view.toggle().setValue(true);
  expect(view.dialog().text()).toContain("Enable Google?");
  expect(view.dialog().text()).toContain(
    "test access expires after seven days",
  );
  await view.button("Cancel")!.trigger("click");
  expect(view.toggle().element.checked).toBe(false);
  expect(document.activeElement).toBe(view.toggle().element);
  await view.toggle().setValue(true);
  await view.button("Enable Google")!.trigger("click");
  await flushPromises();
  expect(view.text()).toContain("Switch from Gmail to Google");
  expect(view.text()).toContain(
    "Install Google and connect your Gmail account",
  );
  expect(view.button(switchPlugins)).toBeUndefined();
  await view.button(installGoogle)!.trigger("click");
  await flushPromises();
  expect(native).toHaveBeenLastCalledWith("google_install", {
    scope,
    install: true,
  });
  expect(migration).not.toHaveBeenCalled();
  expect(view.text()).toContain(
    "Your existing Gmail connection stays unchanged",
  );
  await view.button(switchPlugins)!.trigger("click");
  await flushPromises();
  expect(view.dialog().get('[role="alert"]').text()).toContain(
    "The plugin draft could not be loaded",
  );
  await view.button("Dismiss")!.trigger("click");
  await view.button(switchPlugins)!.trigger("click");
  await flushPromises();
  expect(migration.mock.calls[1]?.[0]).toContain("(`situate-google`): inbox.");
  expect(migration.mock.calls[1]?.[0]).not.toContain("summary");
  await view.toggle().setValue(false);
  await flushPromises();
  expect(view.text()).not.toContain("Switch from Gmail to Google");
});

it.each([true, false])(
  "offers guidance but no chat without Gmail dependents (Gmail installed: %s)",
  async (gmailInstalled) => {
    native
      .mockResolvedValueOnce(true)
      .mockResolvedValueOnce(true)
      .mockResolvedValueOnce(false);
    const migrate = vi.fn();
    const view = setup({
      workspaceScope: scope,
      connection: "google",
      plugins: googlePlugins(
        gmailInstalled ? [["situate-gmail"]] : [["inbox", ["situate-gmail"]]],
      ),
      onMigrateGmail: migrate,
    });
    await flushPromises();
    expect(view.text().includes("Switch from Gmail to Google")).toBe(
      gmailInstalled,
    );
    expect(view.button(switchPlugins)).toBeUndefined();
    expect(migrate).not.toHaveBeenCalled();
  },
);

it("shows a plugin inventory error rather than suggesting a migration from stale state", async () => {
  native
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(false);
  const view = setup({
    workspaceScope: scope,
    connection: "google",
    plugins: googlePlugins([["situate-gmail"]], "native.plugins.readFailed"),
  });
  await flushPromises();
  expect(view.dialog().get('[role="alert"]').text()).not.toBe("");
  expect(view.text()).not.toContain("Switch from Gmail to Google");
  expect(view.toggle().element.checked).toBe(true);
});

it("asks before updating Google settings and restores focus when cancelled", async () => {
  native
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true);
  const view = setup({ workspaceScope: scope, connection: "google" });
  await flushPromises();
  await view.button(updateGoogle)!.trigger("click");
  expect(view.dialog().text()).toContain(
    "Your connected accounts and permissions stay the same",
  );
  expect(native).toHaveBeenCalledTimes(3);
  await view.button("Cancel")!.trigger("click");
  expect(document.activeElement).toBe(view.button(updateGoogle)!.element);
  await view.button(updateGoogle)!.trigger("click");
  await view
    .dialog()
    .findAll("button")
    .find((button) => button.text() === updateGoogle)!
    .trigger("click");
  await flushPromises();
  expect(native).toHaveBeenLastCalledWith("google_install", {
    scope,
    install: true,
    update: true,
  });
  expect(view.button(updateGoogle)).toBeUndefined();
  expect(document.activeElement).toBe(view.toggle().element);
});
