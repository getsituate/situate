import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { shallowReactive } from "vue";
import { t } from "@situate/localization";
import PluginDeviceSetup from "./PluginDeviceSetup.vue";
import type { RuntimePlugin, PluginRuntime } from "./runtime";

const recovery = vi.hoisted(() => ({ value: false }));
vi.mock("../recovery", () => ({ recoveryMode: () => recovery.value }));
enableAutoUnmount(afterEach);
beforeEach(() => {
  recovery.value = false;
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
});

function plugin(id: string, extra: Partial<RuntimePlugin> = {}): RuntimePlugin {
  return {
    id,
    incarnation: "inc-" + id,
    status: "disabled",
    enabled: false,
    activationPending: true,
    error: null,
    offer: { revision: "source-" + id, suggested: true },
    manifest: {
      id,
      name: id,
      description: id,
      skills: [],
      schemaVersion: 3,
      platforms: ["windows"],
      deviceSetup: false,
    },
    ...extra,
  };
}
function fixture(plugins: RuntimePlugin[], trusted = false, linked = true) {
  const state = shallowReactive({
    status: "ready",
    plugins,
    trusted,
    platform: "windows",
  });
  const develop = vi.fn().mockResolvedValue(undefined);
  const applySetup = vi.fn().mockResolvedValue(undefined);
  const runtime = {
    scope: "one",
    state,
    applySetup,
  } as unknown as PluginRuntime;
  const wrapper = mount(PluginDeviceSetup, {
    props: { plugins: Promise.resolve(runtime), develop, linked },
    attachTo: document.body,
  });
  return { wrapper, applySetup, develop, state };
}
const local = () =>
  plugin("converter", {
    deviceSetupRequired: true,
    manifest: {
      ...plugin("converter").manifest!,
      deviceSetup: { version: 2, instructions: "Verify the encoder" },
    },
  });
const port = () =>
  plugin("finder", { blockedBy: { reason: "platform", pluginId: "finder" } });

function older(id: string) {
  const p = plugin(id, { offer: { revision: id, suggested: false } });
  delete p.manifest!.deviceSetup;
  return p;
}

it("requests activation in one chat only for the selected legacy plugins", async () => {
  const first = older("old");
  const second = older("other");
  delete second.manifest!.platforms;
  second.manifest!.deviceSetup = false;
  const { wrapper, applySetup, develop } = fixture(
    [
      first,
      second,
      older("unpublished"),
      { ...older("off"), activationPending: false },
      {
        ...older("draft"),
        offer: { revision: "edited", suggested: false, draft: true },
      },
      {
        ...older("later"),
        offer: { revision: "later", suggested: false, deferred: true },
      },
    ],
    true,
    false,
  );
  await flushPromises();
  const choices = wrapper.findAll('[role="group"] input');
  expect(choices).toHaveLength(3);
  expect(wrapper.findAll('[role="group"] input:checked')).toHaveLength(0);
  await choices[0].setValue(true);
  await choices[1].setValue(true);
  expect(develop).not.toHaveBeenCalled();
  await wrapper.findAll("button").at(-1)!.trigger("click");
  await flushPromises();
  expect(applySetup).toHaveBeenCalledExactlyOnceWith([], false, true, [
    {
      pluginId: "unpublished",
      incarnation: "inc-unpublished",
      revision: "unpublished",
    },
  ]);
  expect(develop.mock.calls[0][0]).not.toContain("unpublished");
  expect(develop).toHaveBeenCalledExactlyOnceWith(
    expect.stringContaining("old, other"),
  );
});

it("does not bypass missing prerequisites when enabling without AI", async () => {
  const { wrapper } = fixture([older("legacy"), local()], false, false);
  await flushPromises();
  await wrapper
    .findAll("label")
    .find((label) => label.text() === "legacy")!
    .get("input")
    .setValue(true);
  const manual = t("pluginManagement.enableWithoutAI");
  expect(wrapper.text()).not.toContain(manual);
  await wrapper
    .findAll("label")
    .find((label) => label.text() === "converter")!
    .get("input")
    .setValue(false);
  expect(wrapper.text()).toContain(manual);
});

it("offers local packages without a selection but never opts in to unchecked changes", async () => {
  const { wrapper, applySetup } = fixture(
    [plugin("unconfirmed", { offer: { revision: "new", suggested: false } })],
    true,
    false,
  );
  await flushPromises();
  expect(wrapper.get('[role="group"] input').element).toHaveProperty(
    "checked",
    false,
  );
  expect(applySetup).not.toHaveBeenCalled();
});

it("only offers a saved conflict copy on request and leaves it unchecked", async () => {
  const id = "garden-conflict-0123456789abcdef0123456789abcdef";
  const copy = plugin(id, { offer: { revision: "copy", suggested: false } });
  copy.manifest!.name = "Garden";
  const { wrapper, applySetup, develop } = fixture([copy], true);
  await flushPromises();
  expect(wrapper.find("dialog").exists()).toBe(false);
  await wrapper.setProps({ request: { id } });
  await flushPromises();
  expect(wrapper.get('[role="group"]').text()).toContain(
    '⟦syncExchange.pluginCopy:{"name":"Garden"}⟧',
  );
  expect(wrapper.get('[role="group"] input').element).toHaveProperty(
    "checked",
    false,
  );
  expect(applySetup).not.toHaveBeenCalled();
  expect(develop).not.toHaveBeenCalled();
});

it("does not automatically enable a suggested legacy revision even with trust", async () => {
  const p = older("incomplete");
  p.offer!.suggested = true;
  const { wrapper, applySetup, develop } = fixture([p], true, false);
  await flushPromises();
  expect(wrapper.find("dialog").exists()).toBe(true);
  await wrapper.get("dialog").trigger("cancel");
  await flushPromises();
  expect(applySetup).toHaveBeenCalledExactlyOnceWith([], false, undefined, [
    {
      pluginId: "incomplete",
      incarnation: "inc-incomplete",
      revision: "incomplete",
    },
  ]);
  expect(develop).not.toHaveBeenCalled();
});

it("uses one development assignment for local prerequisites and platform changes only on request", async () => {
  const { wrapper, applySetup, develop } = fixture([
    plugin("board"),
    local(),
    port(),
    plugin("off", { activationPending: false }),
    plugin("future", { requiredAppVersion: "2099.1.1" }),
  ]);
  await flushPromises();
  expect(wrapper.text()).not.toContain("Verify the encoder");
  expect(wrapper.text()).not.toContain("future");
  expect(wrapper.findAll("input")).toHaveLength(4);
  expect(develop).not.toHaveBeenCalled();
  await wrapper.findAll("button").at(-1)!.trigger("click");
  await flushPromises();
  expect(applySetup).toHaveBeenCalledWith(
    [{ pluginId: "board", incarnation: "inc-board", revision: "source-board" }],
    false,
    false,
    [],
  );
  expect(develop).toHaveBeenCalledTimes(1);
  expect(develop.mock.calls[0][0]).toContain("converter, finder");
  expect(develop.mock.calls[0][0]).toContain(
    t("pluginManagement.verifyPlatform", {
      platform: "windows",
      plugins: "finder",
    }),
  );
  expect(develop.mock.calls[0][0]).not.toContain("Verify the encoder");
  expect(wrapper.find("dialog").exists()).toBe(false);
});

it("defers setup and allows a later choice without starting unselected work", async () => {
  const { wrapper, applySetup, develop } = fixture([local(), port()]);
  await flushPromises();
  await wrapper.findAll("button")[0].trigger("click");
  await flushPromises();
  expect(applySetup).toHaveBeenCalledWith([], false, undefined, [
    {
      pluginId: "converter",
      incarnation: "inc-converter",
      revision: "source-converter",
    },
    {
      pluginId: "finder",
      incarnation: "inc-finder",
      revision: "source-finder",
    },
  ]);
  expect(develop).not.toHaveBeenCalled();
  await wrapper.setProps({ request: { id: "finder" } });
  await flushPromises();
  await wrapper.findAll("button").at(-1)!.trigger("click");
  await flushPromises();
  expect(develop).toHaveBeenCalledTimes(1);
  expect(develop.mock.calls[0][0]).toContain("finder");
  expect(develop.mock.calls[0][0]).not.toContain("converter");
  expect(applySetup).toHaveBeenCalledTimes(1);
});

it("requires explicit selection when an older workspace has no published suggestion", async () => {
  const { wrapper, applySetup } = fixture([
    plugin("legacy", { offer: { revision: "unconfirmed", suggested: false } }),
    plugin("ready"),
  ]);
  await flushPromises();
  const legacy = wrapper
    .findAll("label")
    .find((label) => label.text().includes("legacy"))!
    .get("input");
  expect(legacy.element.checked).toBe(false);
  await legacy.setValue(true);
  await wrapper.findAll("button").at(-1)!.trigger("click");
  expect(applySetup).toHaveBeenCalledWith(
    [
      {
        pluginId: "legacy",
        incarnation: "inc-legacy",
        revision: "unconfirmed",
      },
      { pluginId: "ready", incarnation: "inc-ready", revision: "source-ready" },
    ],
    false,
    false,
    [],
  );
});

it("keeps the selection across searches and leaves deferred and unconfirmed plugins out of bulk selection", async () => {
  const ordinary = Array.from({ length: 98 }, (_, i) => plugin("note-" + i));
  const { wrapper, applySetup } = fixture([
    ...ordinary,
    plugin("note-old", { offer: { revision: "old", suggested: false } }),
    plugin("note-later", {
      offer: { revision: "later", suggested: true, deferred: true },
    }),
  ]);
  await flushPromises();
  await wrapper.get("dialog").trigger("cancel");
  await flushPromises();
  applySetup.mockClear();
  await wrapper.setProps({ request: {} });
  const filter = wrapper.get('input[type="search"]');
  await filter.setValue("NOTE-9");
  expect(wrapper.findAll('input[type="checkbox"]:checked')).toHaveLength(9);
  await wrapper.get('[role="group"] button').trigger("click");
  await filter.setValue("missing");
  expect(wrapper.findAll('[role="group"] input')).toHaveLength(0);
  await filter.setValue("");
  expect(wrapper.findAll('[role="group"] input:checked')).toHaveLength(89);
  await wrapper.get('[role="group"] button').trigger("click");
  await wrapper.findAll("button").at(-1)!.trigger("click");
  const [packages, , , deferred] = applySetup.mock.calls[0];
  expect(packages.map((p: { pluginId: string }) => p.pluginId)).toEqual(
    ordinary.map((p) => p.id),
  );
  expect(deferred.map((p: { pluginId: string }) => p.pluginId)).toEqual([
    "note-old",
    "note-later",
  ]);
});

it("lets users turn off automatic activation without a pending selection or chat", async () => {
  const { wrapper, applySetup, develop } = fixture([], true);
  await flushPromises();
  await wrapper.setProps({ request: {} });
  const trust = wrapper.get('input[type="checkbox"]');
  expect(trust.element).toHaveProperty("checked", true);
  const save = wrapper.findAll("button").at(-1)!;
  expect(save.element.disabled).toBe(true);
  await trust.setValue(false);
  await save.trigger("click");
  expect(applySetup).toHaveBeenCalledExactlyOnceWith([], false, false, []);
  expect(develop).not.toHaveBeenCalled();
});

it("starts selected compatible revisions dependency first after trust, not drafts or disabled dependencies", async () => {
  const user = plugin("report");
  user.manifest!.dependencies = ["connection"];
  const blocked = plugin("blocked");
  blocked.manifest!.dependencies = ["off"];
  const { applySetup, develop } = fixture(
    [
      user,
      blocked,
      plugin("connection"),
      plugin("off", { activationPending: false }),
      plugin("draft", { offer: { revision: "draft", suggested: false } }),
      port(),
      local(),
    ],
    true,
  );
  await flushPromises();
  expect(applySetup).toHaveBeenCalledExactlyOnceWith(
    [
      {
        pluginId: "connection",
        incarnation: "inc-connection",
        revision: "source-connection",
      },
      {
        pluginId: "report",
        incarnation: "inc-report",
        revision: "source-report",
      },
    ],
    true,
    undefined,
    [],
  );
  expect(develop).not.toHaveBeenCalled();
});
it("never starts or prompts during recovery", async () => {
  recovery.value = true;
  const { wrapper, applySetup } = fixture([plugin("board"), port()], true);
  await flushPromises();
  expect(wrapper.find("dialog").exists()).toBe(false);
  expect(applySetup).not.toHaveBeenCalled();
});
it("requires a fresh choice if a draft changes after opening it from its card", async () => {
  const draft = plugin("draft", {
    offer: { revision: "first", suggested: false },
  });
  const { wrapper, state, applySetup, develop } = fixture([draft]);
  await wrapper.setProps({ linked: false, request: { id: "draft" } });
  await flushPromises();
  const choice = wrapper.get('[role="group"] input');
  expect(choice.element).toHaveProperty("checked", false);
  await choice.setValue(true);
  state.plugins = [
    plugin("draft", { offer: { revision: "second", suggested: false } }),
  ];
  await wrapper.findAll("button").at(-1)!.trigger("click");
  expect(wrapper.emitted("error")).toHaveLength(1);
  expect(applySetup).not.toHaveBeenCalled();
  expect(develop).not.toHaveBeenCalled();
});

it("still revokes trust when the selected plugin changes before submission", async () => {
  const { wrapper, state, applySetup, develop } = fixture([local()], true);
  await flushPromises();
  await wrapper.findAll('input[type="checkbox"]').at(-1)!.setValue(false);
  state.plugins = [{ ...local(), incarnation: "replacement" }];
  await wrapper.findAll("button").at(-1)!.trigger("click");
  await flushPromises();
  expect(applySetup).toHaveBeenCalledExactlyOnceWith([], false, false);
  expect(wrapper.emitted("error")).toHaveLength(1);
  expect(develop).not.toHaveBeenCalled();
});

it("rejects a replaced installation while the dialog is open", async () => {
  const { wrapper, state, applySetup, develop } = fixture([local()]);
  await flushPromises();
  state.plugins = [{ ...local(), incarnation: "replacement" }];
  await wrapper.findAll("button").at(-1)!.trigger("click");
  expect(wrapper.emitted("error")).toHaveLength(1);
  expect(develop).not.toHaveBeenCalled();
  expect(applySetup).not.toHaveBeenCalled();
});
