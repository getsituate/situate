import { describe, expect, it } from "vitest";
import type { Call } from "./model";
import { activeQuestion } from "./question";
import { toolCallExamples, toolCallFixture } from "./tool-call-examples";

const clientTools = [
  "activate_plugin_changes",
  "ask_question",
  "change_workspace_layout",
  "check_plugin_changes",
  "copy",
  "create_batch",
  "edit",
  "enter_plugin_development",
  "find",
  "grep",
  "history",
  "inspect_plugin",
  "inspect_plugin_changes",
  "inspect_workspace_layout",
  "link_file",
  "list_conversations",
  "load_copy_import_skill",
  "load_plugin_skill",
  "ls",
  "move",
  "open_conversation",
  "open_view",
  "propose_working_method",
  "read",
  "read_conversation",
  "read_keyboard_shortcuts",
  "read_plugin_design",
  "read_plugin_development",
  "read_revision",
  "reveal_content",
  "shell",
  "show_imported_files",
  "start_chat",
  "start_plugin_development",
  "update_keyboard_shortcut",
  "web_fetch",
  "web_search",
  "write",
];

describe("tool call examples", () => {
  it("covers fixed client tools and attributes a dynamically named tool", () => {
    const calls = toolCallExamples
      .flatMap((example) => toolCallFixture(example, true))
      .filter((event): event is Call => event.kind === "call");
    expect(
      [
        ...new Set(
          calls.filter((call) => !call.pluginName).map((call) => call.tool),
        ),
      ].sort(),
    ).toEqual(clientTools);
    expect(calls.filter((call) => call.pluginName)).toMatchObject([
      {
        tool: "plugin_1b19f884c467e825_sendStatusReport",
        pluginName: "Gmail status report",
        state: "error",
      },
    ]);
  });

  it.each(toolCallExamples)(
    "%s keeps distinct IDs and inspectable inputs",
    (example) => {
      const events = toolCallFixture(example, true);
      expect(new Set(events.map((event) => event.id)).size).toBe(events.length);
      for (const event of events) {
        if (event.kind !== "call") continue;
        expect(JSON.parse(event.input)).toEqual(event.args);
        if (event.resultFormat !== "prose")
          expect(JSON.parse(event.result)).toBeTypeOf("object");
      }
    },
  );

  it("shows a valid question separately from a rejected call", () => {
    const complete = toolCallFixture("tools-questions", true);
    expect(activeQuestion(complete)?.options).toHaveLength(2);
    expect(
      complete.filter(
        (event) => event.kind === "call" && event.tool === "ask_question",
      ),
    ).toMatchObject([{ state: "error" }]);
    expect(
      activeQuestion(toolCallFixture("tools-questions", false)),
    ).toBeUndefined();
  });
});
