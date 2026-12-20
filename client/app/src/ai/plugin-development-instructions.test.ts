import { expect, test } from "vitest";
import { pluginDevelopmentInstructions } from "./plugin-development-instructions";
import template from "./plugin-development-instructions.md?raw";
import authoring from "./plugin-authoring/package.md?raw";
import checks from "./plugin-authoring/checks.md?raw";

test("the shared prompt has one starting-context substitution", () => {
  expect(template.match(/\{\{starting_context\}\}/g)).toHaveLength(1);
  const unselected = pluginDevelopmentInstructions({ version: 2 });
  const selected = pluginDevelopmentInstructions({
    version: 2,
    pluginId: "sample",
  });
  expect(unselected).toContain("No starting plugin is selected.");
  expect(unselected).not.toContain("Starting context:");
  expect(selected).toContain("Starting context: sample.");
  expect(selected).not.toContain("No starting plugin is selected.");
  expect(selected).not.toContain("{{starting_context}}");
});

test("view authoring connects immediate feedback to revision-safe saves and checks", () => {
  const prompt = pluginDevelopmentInstructions({ version: 2 });
  expect(prompt).toContain("responsive view guidance in `package`");
  expect(authoring).toContain("### Responsive views");
  expect(authoring).toContain("Serialize writes to the same file");
  expect(authoring).toContain("ignore stale responses");
  expect(checks).toContain("Verify the stored result");
});

test("authoring defers technical contracts to the matching task", () => {
  const prompt = pluginDevelopmentInstructions({ version: 2 });
  expect(prompt).toContain(
    'Before writing or changing plugin code, read `read_plugin_development` with `resource: "package"`',
  );
  expect(prompt).toContain(
    "load `index`. Read the relevant `topic` from `sdk-view` for view code, `sdk-service` for service code, or `sdk-check` for check scripts",
  );
  expect(prompt).toContain(
    "When changing a view or its text, read `read_plugin_design`",
  );
  expect(prompt).toContain(
    'Read `read_plugin_development` with `resource: "checks"` before checking or activating',
  );
  expect(prompt).toContain(
    'When asked to create a theme or change Situate\'s own appearance, read `read_plugin_design` with `resource: "themes"`',
  );
  expect(prompt).toContain(
    "Settings → Appearance → Theme. Leave selection to the user.",
  );
  expect(prompt).not.toContain("--situate-");
  expect(prompt).not.toContain("schemaVersion");
  expect(prompt).not.toContain("context.process.run");
});
