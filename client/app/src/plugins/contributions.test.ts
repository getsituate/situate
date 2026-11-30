import { webcrypto } from "node:crypto";
import { describe, expect, it, vi } from "vitest";
import {
  pluginToolPrefix,
  validateToolDescriptors,
  validateUiContributions,
} from "./contributions";

const tool = {
  name: "plugin_0123456789abcdef_lookup",
  description: "Synthetic lookup",
  parameters: {
    type: "object",
    properties: { query: { type: "string" } },
    required: ["query"],
  },
};
const view = {
  id: "demo:main",
  title: () => "Main",
  icon: "folder",
  component: { render: () => null },
};

describe("plugin contribution boundaries", () => {
  it.each([
    { tools: [] },
    { exports: { run: () => null } },
    { views: [{ ...view, id: "other:main" }] },
    { views: [{ ...view, title: "Main" }] },
    { views: [{ ...view, component: null }] },
    { views: [{ ...view, availability: false }] },
    { views: [view], settings: view },
    { components: { invalid: null } },
    { dispose: true },
  ])("rejects invalid UI contributions: %j", (value) => {
    expect(() => validateUiContributions(value, "demo")).toThrow(
      "plugins.invalidContributions",
    );
  });

  it.each([undefined, null, "", "  ", "unknown", "toString"])(
    "uses the plugin icon on load and rejects %j when checking a publication",
    (icon) => {
      const legacy = { ...view, icon };
      expect(
        validateUiContributions({ views: [legacy] }, "demo").views,
      ).toEqual([{ ...view, icon: "plugins" }]);
      expect(legacy.icon).toBe(icon);
      expect(() =>
        validateUiContributions({ views: [legacy] }, "demo", true),
      ).toThrow("plugins.viewIconRequired");
    },
  );

  it("preserves availability hooks without invoking them during validation", () => {
    const availability = vi.fn(() => ({ status: "missing" as const }));
    const result = validateUiContributions(
      { views: [{ ...view, availability }] },
      "demo",
    );
    expect(result.views?.[0]?.availability).toBe(availability);
    expect(availability).not.toHaveBeenCalled();
  });

  it("allows access settings but not workspace views or components on strict providers", () => {
    expect(
      validateUiContributions({ settings: view }, "demo", true, true).settings,
    ).toEqual(view);
    for (const contributions of [
      { views: [view] },
      { components: { Card: view.component } },
    ]) {
      expect(() =>
        validateUiContributions(contributions, "demo", true, true),
      ).toThrow("plugins.providerContributions");
    }
  });

  const theme = {
    id: "paper",
    title: "Paper",
    variables: { "--situate-paper": "white" },
  };

  it.each(["folder", { path: "M5 4H19V20H5ZM8 8H16" }])(
    "publishes theme preview color and an optional %j icon",
    (icon) => {
      const entry = {
        ...theme,
        preview: { color: "oklch(70% 0.15 150)", icon },
      };
      expect(
        validateUiContributions(
          { themes: [entry, { ...theme, id: "plain" }] },
          "demo",
        ).themes,
      ).toEqual([entry, { ...theme, id: "plain" }]);
    },
  );

  it.each([
    { color: " " },
    { icon: "unknown" },
    { icon: { path: '<svg onload="run()"/>' } },
  ])("rejects malformed theme preview metadata: %j", (preview) => {
    expect(() =>
      validateUiContributions({ themes: [{ ...theme, preview }] }, "demo"),
    ).toThrow("plugins.invalidContributions");
  });

  it("preserves the brand artwork choice without changing themes that omit it", () => {
    const dark = { ...theme, id: "dark", brandAssets: "on-dark" };
    const light = { ...theme, id: "light", brandAssets: "on-light" };
    expect(
      validateUiContributions({ themes: [theme, dark, light] }, "demo").themes,
    ).toEqual([theme, dark, light]);
    expect(() =>
      validateUiContributions(
        { themes: [{ ...theme, brandAssets: "auto" }] },
        "demo",
      ),
    ).toThrow("plugins.invalidContributions");
  });

  it("requires an explicit shortcut choice and rejects duplicate action IDs", () => {
    const action = { id: "go", title: "Open notes", run() {} };
    expect(() =>
      validateUiContributions({ actions: [action] }, "demo"),
    ).toThrow("plugins.invalidContributions");
    expect(() =>
      validateUiContributions(
        {
          shortcuts: [action],
          actions: [{ ...action, shortcut: false }],
        },
        "demo",
      ),
    ).toThrow("plugins.invalidContributions");
    expect(() =>
      validateUiContributions(
        {
          actions: [{ ...action, shortcut: { defaults: { macos: "Meta+Q" } } }],
        },
        "demo",
      ),
    ).toThrow("plugins.invalidContributions");
  });

  it("preserves ordinary views, settings and explicit component exports", () => {
    const component = { render: () => null };
    const dispose = vi.fn();
    expect(
      validateUiContributions(
        {
          views: [view],
          settings: { ...view, id: "demo:settings" },
          components: { Card: component },
          dispose,
        },
        "demo",
        true,
      ),
    ).toEqual({
      views: [view],
      settings: { ...view, id: "demo:settings" },
      components: { Card: component },
      dispose,
    });
  });

  it.each([
    [{ ...tool, name: "invalid:name" }],
    [{ ...tool, name: "a".repeat(65) }],
    [
      {
        ...tool,
        parameters: { type: "object", properties: { query: "string" } },
      },
    ],
    [{ ...tool, parameters: { type: "object", required: [2] } }],
    [tool, tool],
  ])("rejects invalid or duplicate descriptors: %j", (...tools) => {
    expect(() => validateToolDescriptors(tools, new Set())).toThrow(
      "plugins.invalidContributions",
    );
  });

  it("rejects collisions and copies only serializable definition fields", () => {
    expect(() => validateToolDescriptors([tool], new Set([tool.name]))).toThrow(
      "plugins.invalidContributions",
    );
    const descriptors = validateToolDescriptors(
      [{ ...tool, execute: () => null, pluginId: "demo" }],
      new Set(),
    );
    expect(descriptors).toEqual([tool]);
    expect(descriptors[0].parameters).not.toBe(tool.parameters);
    expect(() => structuredClone(descriptors)).not.toThrow();
  });

  it("uses the bounded SHA-256 namespace", async () => {
    vi.stubGlobal("crypto", webcrypto);
    expect(await pluginToolPrefix("demo")).toBe("plugin_2a97516c354b6884_");
  });
});
