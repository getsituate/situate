import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, expect, it, vi } from "vitest";
import { loadHostModules } from "./module";
import type { PluginUiContributions, PluginUiHost } from "./types";

type SettingsHost = Pick<
  PluginUiHost,
  "vue" | "ui" | "localization" | "service"
>;
const path = "../../src-tauri/plugins/google/ui.js";
const modules = import.meta.glob<{
  default: (host: SettingsHost) => PluginUiContributions;
}>("../../src-tauri/plugins/google/ui.js", { eager: true });

enableAutoUnmount(afterEach);
afterEach(() => vi.unstubAllGlobals());

async function openSettings(invoke: SettingsHost["service"]["invoke"]) {
  vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false);
  const host = await loadHostModules();
  const { settings } = modules[path].default({ ...host, service: { invoke } });
  return mount(settings!.component, { attachTo: document.body });
}

function deferredAccounts() {
  let resolve!: (accounts: unknown[]) => void;
  const promise = new Promise<unknown[]>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

it("shows loading, not a retry, until the first account lookup succeeds", async () => {
  const accounts = deferredAccounts();
  const view = await openSettings(() => accounts.promise);

  expect(view.text()).not.toContain("Try again");
  expect(view.get('[role="status"]').text()).toBe("Loading accounts…");
  expect(view.text()).not.toContain("Connect account");

  accounts.resolve([]);
  await flushPromises();
  expect(view.find('[role="status"]').exists()).toBe(false);
  expect(view.get("button").text()).toBe("Connect account");
});

const account = {
  id: "test-account",
  email: "calendar@example.test",
  permissions: ["read", "calendarOwnAvailability"],
  missing: ["calendarCreateOwnedEvents"],
  partial: true,
  reconnect: false,
};

function button(view: Awaited<ReturnType<typeof openSettings>>, label: string) {
  return view.findAll("button").find((item) => item.text() === label)!;
}

function checkbox(
  view: Awaited<ReturnType<typeof openSettings>>,
  label: string,
) {
  return view
    .findAll("label")
    .find((item) => item.text() === label)!
    .get<HTMLInputElement>("input");
}

it("begins with five unchecked actions and preserves selected individual rights when leaving the draft", async () => {
  const invoke = vi.fn().mockResolvedValue([]);
  const view = await openSettings(invoke);
  await flushPromises();
  await button(view, "Connect account").trigger("click");
  const common = view.findAll<HTMLInputElement>('input[type="checkbox"]');
  expect(common).toHaveLength(5);
  expect(common.every((input) => !input.element.checked)).toBe(true);
  await button(view, "More Gmail permissions").trigger("click");
  await button(view, "More Google Calendar permissions").trigger("click");
  expect(view.findAll('input[type="checkbox"]')).toHaveLength(41);
  await checkbox(view, "Send email").setValue(true);
  await button(view, "Fewer Gmail permissions").trigger("click");
  expect(view.text()).toContain("Still selected: Send email");
  await button(view, "Back to accounts").trigger("click");
  expect(document.activeElement).toBe(button(view, "Connect account").element);
  await button(view, "Connect account").trigger("click");
  await button(view, "More Gmail permissions").trigger("click");
  expect(checkbox(view, "Send email").element.checked).toBe(true);
  expect(invoke).toHaveBeenCalledExactlyOnceWith("listAccounts", {});
});

it("edits one service without changing other accounts or asking again for denied permissions", async () => {
  const other = {
    ...account,
    id: "second-account",
    email: "mail@example.test",
  };
  const granted = {
    ...account,
    permissions: [...account.permissions, "draft"],
    missing: [],
  };
  const invoke = vi
    .fn()
    .mockResolvedValueOnce([account, other])
    .mockResolvedValueOnce(granted);
  const view = await openSettings(invoke);
  await flushPromises();
  await view
    .get('[aria-label="Edit permissions for Gmail: calendar@example.test"]')
    .trigger("click");
  expect(view.get("h1").text()).toBe("Edit Gmail permissions");
  expect(view.text()).not.toContain("Check your availability");
  await checkbox(view, "Manage drafts").setValue(true);
  expect(view.text()).toContain(
    "Still selected: Read and search email · Check your availability",
  );
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("authorize", {
    id: expect.any(String),
    accountId: account.id,
    permissions: ["read", "calendarOwnAvailability", "draft"],
  });
  expect(view.findAll("article h2").map((item) => item.text())).toEqual([
    account.email,
    other.email,
  ]);
  expect(view.get("article h2").element).toBe(document.activeElement);
});

it("confirms revocation separately and shows reconnection after canceled sign-in", async () => {
  const revoked = {
    ...account,
    permissions: ["read"],
    missing: [],
    reconnect: true,
  };
  const invoke = vi
    .fn()
    .mockResolvedValueOnce([account])
    .mockRejectedValueOnce("native.google.cancelled")
    .mockResolvedValueOnce([revoked]);
  const view = await openSettings(invoke);
  await flushPromises();
  await view
    .get(
      '[aria-label="Edit permissions for Google Calendar: calendar@example.test"]',
    )
    .trigger("click");
  expect(
    checkbox(view, "Create events on calendars you own").element.checked,
  ).toBe(false);
  await checkbox(view, "Check your availability").setValue(false);
  await view.get("form").trigger("submit");
  expect(view.get("dialog").text()).toContain(
    "other workspaces or on other devices",
  );
  expect(view.get("dialog li").text()).toBe("Check your availability");
  await button(view, "Cancel").trigger("click");
  expect(view.find("dialog").exists()).toBe(false);
  expect(invoke).toHaveBeenCalledTimes(1);
  await view.get("form").trigger("submit");
  await button(view, "Revoke and reconnect").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenNthCalledWith(2, "authorize", {
    id: expect.any(String),
    accountId: account.id,
    permissions: ["read"],
  });
  expect(view.get('[role="status"]').text()).toBe(
    "Reconnect this account to use it.",
  );
  expect(checkbox(view, "Check your availability").element.checked).toBe(false);
});

it("offers a retry after a failed lookup and hides it while the retry runs", async () => {
  const accounts = deferredAccounts();
  const view = await openSettings(
    vi
      .fn()
      .mockRejectedValueOnce("native.google.storage")
      .mockReturnValueOnce(accounts.promise),
  );
  await flushPromises();
  expect(view.get('[role="alert"]').text()).toContain(
    "could not be read or saved",
  );
  await view.get("dialog button").trigger("click");
  expect(view.get("button").text()).toBe("Try again");
  await view.get("button").trigger("click");
  expect(view.text()).not.toContain("Try again");
  expect(view.get('[role="status"]').text()).toBe("Loading accounts…");

  accounts.resolve([]);
  await flushPromises();
  expect(view.get("button").text()).toBe("Connect account");
});
