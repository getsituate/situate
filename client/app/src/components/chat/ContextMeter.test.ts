import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Status } from "../../ai/api";
import ContextMeter from "./ContextMeter.vue";

enableAutoUnmount(afterEach);
beforeEach(() => {
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
});

const status: Status = {
  available: true,
  config: { provider: "openai", endpoint: null },
  reason: null,
  modelError: null,
  selectedModel: "small",
  catalog: {
    source: "provider",
    models: ["small"],
    selectable: [{ id: "small", contextWindow: 200_000, maxTokens: 32_000 }],
  },
};

test("a model switch changes the budget only after the current request finishes", async () => {
  const view = mount(ContextMeter, {
    attachTo: document.body,
    props: {
      status,
      running: true,
      reading: () => ({
        used: 500_000,
        estimate: {
          tokens: 500_000,
          messageCount: 80,
          window: 1_000_000,
          threshold: 625_000,
        },
      }),
    },
  });
  const button = view.get("button");
  expect(button.text()).toBe("");
  expect(button.attributes("aria-label")).toBe("Context budget used: 80%");
  expect(button.attributes("aria-description")).toContain("625,000 tokens");
  await view.setProps({ running: false });
  expect(button.attributes("aria-label")).toBe("Context budget used: 100%");
  vi.spyOn(button.element, "getBoundingClientRect").mockReturnValue(
    new DOMRect(100, 100, 44, 44),
  );
  await button.trigger("click");
  expect(button.attributes("aria-expanded")).toBe("true");
  const detail = view.get(".context-detail");
  expect(detail.text()).toContain("Context window: 200,000 tokens");
  expect(detail.text()).toContain("Estimated usage: 500,000 tokens");
  expect(detail.text()).toContain("Summary at about 126,000 tokens");
  await view.setProps({ reading: () => ({ used: 630 }) });
  expect(detail.text()).toContain("Context budget used: <1%");
  await view.get('[role="dialog"]').trigger("keydown", { key: "Escape" });
  expect(button.attributes("aria-expanded")).toBe("false");
});

test("unknown usage is distinct from an empty chat and an unavailable catalog", async () => {
  const view = mount(ContextMeter, { props: { status } });
  const button = view.get("button");
  expect(button.attributes("aria-label")).toBe("Context budget used: 0%");
  await view.setProps({ reading: () => ({}) });
  expect(button.attributes("aria-description")).toContain(
    "Usage not yet known",
  );
  expect(button.attributes("aria-description")).toContain("126,000 tokens");
  await view.setProps({
    status: { ...status, catalog: undefined, selectedModel: "missing" },
  });
  await vi.dynamicImportSettled();
  expect(button.attributes("aria-description")).toBe(
    "Context usage not yet known",
  );
  await view.setProps({
    status: {
      ...status,
      catalog: undefined,
      config: {
        provider: "custom",
        endpoint: "https://models.example.test/v1",
      },
    },
    reading: () => ({ used: 10_752 }),
  });
  await flushPromises();
  expect(button.attributes("aria-label")).toBe("Context budget used: 50%");
  expect(button.attributes("aria-description")).toContain("32,768 tokens");
});
