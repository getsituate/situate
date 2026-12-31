import {
  mount,
  flushPromises,
  enableAutoUnmount,
  type DOMWrapper,
} from "@vue/test-utils";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { shallowRef } from "vue";
import { guideNavigationKey } from "../user-guide/guide";
import AiConnections from "./AiConnections.vue";
import {
  forgetConnection,
  getStatus,
  listConnections,
  removeConnection,
  renameConnection,
  selectConnection,
  type Status,
} from "./api";
vi.mock("./api", async (original) => ({
  ...(await original<typeof import("./api")>()),
  forgetConnection: vi.fn(),
  getStatus: vi.fn(),
  listConnections: vi.fn(),
  removeConnection: vi.fn(),
  renameConnection: vi.fn(),
  selectConnection: vi.fn(),
}));
enableAutoUnmount(afterEach);
const first: Status = {
  config: {
    connectionId: "personal",
    label: "Personal",
    provider: "openai",
    endpoint: null,
  },
  available: true,
  reason: null,
  selectedModel: "gpt-4.1",
  modelError: null,
};
const second: Status = {
  ...first,
  config: {
    ...first.config!,
    connectionId: "work",
    label: "Work",
    auth: "oauth",
  },
};
beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(listConnections).mockResolvedValue([first, second]);
  vi.mocked(getStatus).mockResolvedValue(first);
  vi.mocked(selectConnection).mockResolvedValue(second);
  vi.mocked(forgetConnection).mockResolvedValue({
    ...second,
    available: false,
  });
  vi.mocked(renameConnection).mockResolvedValue(second);
  vi.mocked(removeConnection).mockResolvedValue();
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
});
function button(wrapper: Pick<DOMWrapper<Element>, "findAll">, key: string) {
  return wrapper
    .findAll("button")
    .find((button) => button.text() === `⟦${key}⟧`)!;
}
test("same-provider connections have distinct rows and a separate chat connection selector", async () => {
  const wrapper = mount(AiConnections, { props: { scope: "garden" } });
  await flushPromises();
  expect(wrapper.findAll("li strong").map((item) => item.text())).toEqual([
    "Personal",
    "Work",
  ]);
  expect(wrapper.findAll("li select")).toHaveLength(0);
  await wrapper.get("select").setValue("work");
  await flushPromises();
  expect(selectConnection).toHaveBeenCalledWith("garden", "work");
  expect(wrapper.emitted("changed")).toHaveLength(1);
});
test.each([false, true])(
  "offers troubleshooting for a connection that needs attention only with a guide navigation host (%s)",
  async (hosted) => {
    const navigate = vi.fn(async () => true);
    vi.mocked(listConnections).mockResolvedValue([
      first,
      { ...second, available: false },
      {
        ...second,
        config: { ...second.config!, connectionId: "studio", label: "Studio" },
        reason: "native.ai.model.savedUnavailable",
      },
    ]);
    const wrapper = mount(AiConnections, {
      props: { scope: "garden" },
      global: {
        provide: hosted ? { [guideNavigationKey]: shallowRef(navigate) } : {},
      },
    });
    await flushPromises();

    const [ready, unavailable, needsAttention] = wrapper.findAll("li");
    expect(button(ready, "userGuide.connectionHelp")).toBeUndefined();
    const reconnectHelp = button(unavailable, "userGuide.connectionHelp");
    const modelHelp = button(needsAttention, "userGuide.connectionHelp");
    if (hosted) {
      expect(reconnectHelp).toBeDefined();
      await modelHelp.trigger("click");
      expect(navigate).toHaveBeenCalledWith({
        kind: "view",
        viewId: "user-guide",
        contentId: "connect-an-ai-provider#connection-troubleshooting",
      });
    } else {
      expect(reconnectHelp).toBeUndefined();
      expect(modelHelp).toBeUndefined();
    }
  },
);
test("manage shows authentication and destination and separates reconnect from forget", async () => {
  vi.mocked(listConnections).mockResolvedValue([
    {
      ...second,
      config: {
        ...second.config!,
        provider: "custom",
        endpoint: "https://work.example.invalid/v1",
        auth: "api_key",
      },
    },
  ]);
  const wrapper = mount(AiConnections, { props: { scope: "garden" } });
  await flushPromises();
  await button(wrapper.findAll("li")[0], "ai.connections.manage").trigger(
    "click",
  );
  expect(wrapper.get("dialog").text()).toContain(
    "https://work.example.invalid/v1",
  );
  expect(wrapper.get("dialog").text()).toContain("⟦ai.apiKeyMethod⟧");
  expect(
    button(wrapper.get("dialog"), "ai.connections.reconnect"),
  ).toBeDefined();
  expect(button(wrapper.get("dialog"), "ai.connections.forget")).toBeDefined();
  expect(forgetConnection).not.toHaveBeenCalled();
});
test.each(["forget", "remove"] as const)(
  "%s confirms only the addressed connection",
  async (action) => {
    const wrapper = mount(AiConnections, { props: { scope: "garden" } });
    await flushPromises();
    await button(
      wrapper.findAll("li")[1],
      action === "forget"
        ? "ai.connections.manage"
        : "ai.connections.disconnect",
    ).trigger("click");
    if (action === "forget")
      await button(wrapper.get("dialog"), "ai.connections.forget").trigger(
        "click",
      );
    expect(wrapper.get<HTMLDialogElement>("dialog").element.open).toBe(true);
    expect(wrapper.get("dialog").text()).toContain(
      `⟦ai.connections.${action}Effect⟧`,
    );
    expect(forgetConnection).not.toHaveBeenCalled();
    expect(removeConnection).not.toHaveBeenCalled();
    await wrapper.get("dialog form").trigger("submit");
    await flushPromises();
    expect(
      action === "forget" ? forgetConnection : removeConnection,
    ).toHaveBeenCalledWith("garden", "work");
    expect(wrapper.emitted("changed")).toHaveLength(1);
  },
);
test("rename rejects empty and duplicate names, submits the stable identity and restores focus on Escape", async () => {
  const wrapper = mount(AiConnections, {
    props: { scope: "garden" },
    attachTo: document.body,
  });
  await flushPromises();
  const trigger = button(wrapper.findAll("li")[1], "ai.connections.rename");
  await trigger.trigger("click");
  for (const invalid of ["", " personal "]) {
    await wrapper.get("dialog input").setValue(invalid);
    await wrapper.get("dialog form").trigger("submit");
    expect(wrapper.get("dialog input").attributes("aria-invalid")).toBe("true");
    expect(renameConnection).not.toHaveBeenCalled();
  }
  await wrapper.get("dialog input").setValue("Studio");
  await wrapper.get("dialog form").trigger("submit");
  await flushPromises();
  expect(renameConnection).toHaveBeenCalledWith("garden", "work", "Studio");
  await trigger.trigger("click");
  await wrapper.get("dialog").trigger("cancel");
  expect(document.activeElement).toBe(trigger.element);
});
test("background status updates do not erase or replace a failed rename", async () => {
  const wrapper = mount(AiConnections, {
    props: { scope: "garden", statusRevision: 0 },
  });
  await flushPromises();
  await button(wrapper.findAll("li")[1], "ai.connections.rename").trigger(
    "click",
  );
  await wrapper.get("dialog input").setValue("Studio");
  vi.mocked(renameConnection).mockRejectedValueOnce(
    "native.ai.connection.labelInvalid",
  );
  await wrapper.get("dialog form").trigger("submit");
  await flushPromises();
  const error = () => wrapper.get("dialog [role=alert]").text();
  expect(error()).toContain("⟦native.ai.connection.labelInvalid⟧");
  await wrapper.setProps({ statusRevision: 1 });
  await flushPromises();
  expect(error()).toContain("⟦native.ai.connection.labelInvalid⟧");
  vi.mocked(listConnections).mockRejectedValueOnce("native.ai.storage.busy");
  await wrapper.setProps({ statusRevision: 2 });
  await flushPromises();
  expect(error()).toContain("⟦native.ai.connection.labelInvalid⟧");
  await wrapper.get("dialog").trigger("cancel");
  expect(wrapper.get("[role=alert]").text()).toContain(
    "⟦native.ai.storage.busy⟧",
  );
});

test("a fresh device offers ordinary setup without move, copy or association actions", async () => {
  vi.mocked(listConnections).mockResolvedValue([]);
  vi.mocked(getStatus).mockResolvedValue({
    ...first,
    config: null,
    available: false,
    selectedModel: null,
  });
  const wrapper = mount(AiConnections, { props: { scope: "fresh-device" } });
  await flushPromises();
  expect(wrapper.text()).toContain("⟦ai.connections.empty⟧");
  expect(wrapper.text()).not.toContain("⟦ai.connections.move⟧");
  expect(wrapper.text()).not.toContain("⟦ai.connections.fork⟧");
  expect(
    button(wrapper, "ai.connections.add").attributes("disabled"),
  ).toBeUndefined();
});
test("partial reload failures never leave a stale connection marked as ready", async () => {
  const wrapper = mount(AiConnections, {
    props: { scope: "garden", statusRevision: 0 },
  });
  await flushPromises();
  const work = () => wrapper.findAll("li")[1].text();
  expect(work()).toContain("⟦ai.connections.ready⟧");
  vi.mocked(listConnections).mockRejectedValueOnce("native.ai.storage.busy");
  await wrapper.setProps({ statusRevision: 1 });
  await flushPromises();
  expect(work()).not.toContain("⟦ai.connections.ready⟧");
  expect(work()).toContain("⟦ai.connections.unverified⟧");

  vi.mocked(listConnections).mockResolvedValueOnce([
    first,
    { ...second, available: false, reason: "native.ai.access.rejected" },
  ]);
  vi.mocked(getStatus).mockRejectedValueOnce("native.ai.storage.busy");
  await wrapper.setProps({ statusRevision: 2 });
  await flushPromises();
  expect(work()).toContain("⟦native.ai.access.rejected⟧");
  expect(wrapper.text()).not.toContain("⟦ai.connections.selected⟧");
  expect(wrapper.get("[role=alert]").text()).toContain(
    "⟦native.ai.storage.busy⟧",
  );
  await wrapper.get(".connection-retry").trigger("click");
  await flushPromises();
  expect(work()).toContain("⟦ai.connections.ready⟧");
  expect(wrapper.find("[role=alert]").exists()).toBe(false);
});
test("a connection list error still lets the user open setup", async () => {
  vi.mocked(listConnections).mockRejectedValue("native.ai.storage.busy");
  const wrapper = mount(AiConnections, { props: { scope: "garden" } });
  await flushPromises();

  expect(wrapper.get("[role=alert]").text()).toContain(
    "⟦native.ai.storage.busy⟧",
  );
  const add = button(wrapper, "ai.connections.add");
  expect(add.attributes("disabled")).toBeUndefined();
  await add.trigger("click");
  expect(wrapper.get("h1").text()).toBe("⟦ai.chooseAProvider⟧");
  expect(wrapper.emitted("changed")).toBeUndefined();
});
test("failed selection retains current identity and list without emitting success", async () => {
  vi.mocked(selectConnection).mockRejectedValue("native.ai.storage.busy");
  const wrapper = mount(AiConnections, { props: { scope: "garden" } });
  await flushPromises();
  await wrapper.get("select").setValue("work");
  await flushPromises();
  expect(wrapper.get("[role=alert]").text()).toContain(
    "⟦native.ai.storage.busy⟧",
  );
  expect(wrapper.get<HTMLSelectElement>("select").element.value).toBe(
    "personal",
  );
  expect(wrapper.findAll("li")).toHaveLength(2);
  expect(wrapper.emitted("changed")).toBeUndefined();
});
