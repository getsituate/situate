import type { Call, Event, Message } from "./model";

export const toolCallExamples = [
  "tools-files",
  "tools-changes",
  "tools-web-shell",
  "tools-navigation",
  "tools-plugins",
  "tools-questions",
] as const;
export type ToolCallExample = (typeof toolCallExamples)[number];

export function isToolCallExample(example: string): example is ToolCallExample {
  return toolCallExamples.some((name) => name === example);
}

const folder = "Projects/Autumn workshop";
const outline = `${folder}/outline.md`;
const preparation = `${folder}/preparation.md`;
const receipt = "Receipts/OS-812.png";
const revision = "11".repeat(20);
const previous = "22".repeat(20);
const operationComplete = { Complete: { history_revision: revision } };
const chatId = "bed130fd-4bed-4fcc-8c8c-06ada47f4ab4";
const newChatId = "7e7fc08c-fd65-4fa2-965a-076fa3ee0194";
const pluginId = "gmail-status-report";
const reference = (path: string) => ({
  kind: "live",
  workspaceId: "workshop",
  path,
  anchorRevision: revision,
});

function category(tool: string): NonNullable<Call["category"]> {
  if (tool === "web_fetch") return "web";
  if (tool === "read" || tool === "read_revision") return "read";
  if (["find", "grep", "web_search"].includes(tool)) return "search";
  return "other";
}

function call(
  tool: string,
  args: Record<string, unknown>,
  output: object | string,
  options: Partial<
    Pick<
      Call,
      | "state"
      | "pluginName"
      | "resultFormat"
      | "resultImage"
      | "after"
      | "before"
      | "file"
      | "label"
      | "batchFiles"
      | "visible"
    >
  > = {},
  suffix = "",
): Call {
  return {
    kind: "call",
    id: `example-${tool}${suffix}`,
    tool,
    label: tool,
    category: category(tool),
    args,
    input: JSON.stringify(args, null, 2),
    result:
      typeof output === "string" ? output : JSON.stringify(output, null, 2),
    state: "complete",
    visible: false,
    ...options,
  };
}

function message(
  id: string,
  text: string,
  speaker: Message["speaker"] = "assistant",
): Message {
  return { kind: "message", id: `example-${id}`, speaker, text };
}

function textPage(path: string, text: string) {
  return {
    path,
    text,
    offset: 0,
    nextOffset: null,
    totalBytes: new TextEncoder().encode(text).byteLength,
    revision,
  };
}

function files(): Event[] {
  return [
    message(
      "request",
      "Find the workshop notes, check the earlier outline and read the stationery receipt. Link me to the preparation note.",
      "user",
    ),
    call(
      "ls",
      { path: folder, limit: 2 },
      {
        entries: [
          { path: outline, isDirectory: false },
          { path: preparation, isDirectory: false },
        ],
        nextOffset: null,
      },
    ),
    call(
      "find",
      { query: "workshop", limit: 2 },
      {
        entries: [
          { path: folder, isDirectory: true },
          { path: outline, isDirectory: false },
        ],
        nextOffset: 2,
      },
    ),
    call(
      "grep",
      { path: folder, query: "paper" },
      {
        entries: [
          { path: preparation, line: 8, text: "- [ ] Bring paper and pens" },
        ],
        nextOffset: null,
      },
    ),
    call(
      "grep",
      { path: folder, query: "projector" },
      { entries: [], nextOffset: null },
      {},
      "-empty",
    ),
    call(
      "read",
      { path: preparation },
      textPage(
        preparation,
        "# A few things to prepare\n\n- Confirm the room.\n- Bring paper and pens.\n- Put notebooks near the door.\n",
      ),
    ),
    call(
      "read",
      { path: receipt },
      { path: receipt },
      {
        resultImage: {
          src: new URL(
            "../documents/assets/office-receipt.svg",
            import.meta.url,
          ).href,
          alt: "Stationery receipt for notebooks and printer paper, total €42.50",
        },
      },
      "-image",
    ),
    call(
      "history",
      { path: outline, limit: 1 },
      {
        entries: [
          {
            path: outline,
            deleted: false,
            revision: previous,
            message: "Created the outline",
            timestamp: 1781099400,
          },
        ],
        nextOffset: 1,
        total: 2,
      },
    ),
    call(
      "read_revision",
      { path: outline, revision: previous },
      textPage(
        outline,
        "# Autumn workshop\n\nAn afternoon to share ideas.\n\n- Find a room.\n- Choose an opening question.\n",
      ),
    ),
    call(
      "link_file",
      { path: `${folder}/materials.md` },
      { error: "The file is no longer available." },
      { state: "error" },
    ),
    {
      ...message(
        "answer",
        "The earlier outline was shorter. The receipt totals €42.50. Here’s the preparation note.",
      ),
      answer: true,
      files: [{ path: preparation, label: "preparation.md" }],
    },
  ];
}

function fileChange(
  tool: "write" | "edit",
  path: string,
  before: string | null,
  after: string,
  args: Record<string, unknown>,
) {
  return call(
    tool,
    { path, ...args },
    {
      isError: false,
      change: {
        path,
        before,
        after,
        beforeRevision: before === null ? null : previous,
        afterRevision: revision,
      },
      historyRevision: revision,
      warning: null,
      generatedTaskIds: [],
    },
    {
      visible: true,
      file: path,
      label: tool === "write" ? "Created" : "Updated",
      ...(before === null ? {} : { before }),
      after,
    },
  );
}

function changes(): Event[] {
  const checklist = `${folder}/checklist.md`;
  const first =
    "# Workshop checklist\n\n- Put out notebooks.\n- Find a timer.\n";
  const revised = first.replace("Find a timer.", "Bring the blue timer.");
  const room = {
    path: `${folder}/room.md`,
    text: "# Room\n\nSet out chairs in pairs.\n",
  };
  const materials = {
    path: `${folder}/materials.md`,
    text: "# Materials\n\nPaper, pens and spare notebooks.\n",
  };
  const files = [room, materials];
  const entries = [
    room,
    {
      path: materials.path,
      sourcePath: "/Users/example/Documents/Workshop export/materials.md",
    },
  ];
  return [
    message(
      "request",
      "Copy the room and materials notes into the workshop folder, make a checklist, and tidy the old outline files.",
      "user",
    ),
    call(
      "load_copy_import_skill",
      {},
      "# Import copies\n\nLeave the source files unchanged. Keep names and relative paths where possible. Use `sourcePath` for unchanged files, including attachments, and `text` for converted notes.",
      { resultFormat: "prose" },
    ),
    call(
      "create_batch",
      { entries },
      {
        isError: false,
        outcome: operationComplete,
        files: entries.map(({ path }) => ({ path, revision })),
        references: entries.map(({ path }) => reference(path)),
        identityMap: {},
        historyRevision: revision,
      },
      { visible: true, batchFiles: files },
    ),
    call(
      "show_imported_files",
      { paths: entries.map(({ path }) => path), missing: [] },
      {
        files: entries.map(({ path }) => reference(path)),
        missing: [],
        complete: true,
      },
    ),
    fileChange("write", checklist, null, first, {
      text: first,
      expectedRevision: null,
    }),
    fileChange("edit", checklist, first, revised, {
      expectedRevision: previous,
      edits: [{ oldText: "Find a timer.", newText: "Bring the blue timer." }],
    }),
    call(
      "move",
      {
        path: `${folder}/outline-old.md`,
        destination: `${folder}/Archive/outline.md`,
      },
      {
        isError: false,
        path: `${folder}/outline-old.md`,
        destination: `${folder}/Archive/outline.md`,
        outcome: operationComplete,
      },
    ),
    call(
      "copy",
      { path: outline, destination: `${folder}/facilitator-copy.md` },
      {
        isError: false,
        path: outline,
        destination: `${folder}/facilitator-copy.md`,
        outcome: operationComplete,
      },
    ),
    {
      ...message(
        "answer",
        "The room and materials notes are in the workshop folder. The checklist now says to bring the blue timer.",
      ),
      answer: true,
    },
  ];
}

function webShell(): Event[] {
  const stream = (text: string) => ({
    text,
    capturedBytes: text.length,
    totalBytes: text.length,
    truncated: false,
    incomplete: false,
  });
  return [
    message(
      "request",
      "Look up the library’s workshop room and make a plain-text materials list I can paste into an invitation.",
      "user",
    ),
    call(
      "web_search",
      { query: "Northbank Library side room capacity" },
      {
        provider: "keenable",
        results: [
          {
            title: "Northbank Library · Meeting rooms",
            url: "https://northbank.example/rooms",
            description: "Capacity and access for each room at the library.",
          },
          {
            title: "Northbank Library · Getting here",
            url: "https://northbank.example/visit",
            description: "Entrance, parking and opening hours.",
          },
        ],
        failedProviders: [],
      },
    ),
    call(
      "web_fetch",
      { url: "https://northbank.example/rooms" },
      {
        requestedUrl: "https://northbank.example/rooms",
        url: "https://northbank.example/visit/meeting-rooms",
        title: "Meeting rooms",
        content:
          "# Meeting rooms\n\nThe side room seats 12 at tables. The door is step-free.\n\nGroups may bring paper and pens. Please return borrowed chairs to the wall after the session.",
        truncated: false,
        fetchedAt: 1781099400,
      },
    ),
    call(
      "shell",
      {
        command: "printf '%s\\n' 'Paper' 'Pens' 'Spare notebooks'",
        timeoutMs: 5000,
      },
      {
        isError: false,
        commandResult: {
          Ok: {
            outcome: "exited",
            exitCode: 0,
            signal: null,
            stdout: stream("Paper\nPens\nSpare notebooks\n"),
            stderr: stream(""),
          },
        },
        beforeHistoryRevision: revision,
        afterHistoryRevision: revision,
        reconciliationError: null,
        attribution: "uncertainExternalChangesMayCoexist",
      },
    ),
    {
      ...message(
        "answer",
        "The side room seats 12. Bring paper, pens and spare notebooks.",
      ),
      answer: true,
    },
  ];
}

function navigation(): Event[] {
  const action = "chat.new";
  const config = { revision: null, bindings: {} };
  const updated = {
    revision,
    bindings: { macos: { [action]: "Meta+Shift+Y" } },
  };
  const retained = JSON.stringify({
    id: chatId,
    title: "Workshop invitation",
    messages: [
      {
        role: "user",
        content: "What should I ask people to bring?",
        timestamp: 1781099400000,
      },
    ],
    events: [],
    runs: [],
  });
  return [
    message(
      "request",
      "Find the workshop invitation chat, rename its tab, open the outline and start a separate chat to draft a reminder. Change the New Chat shortcut to Command–Shift–Y.",
      "user",
    ),
    call(
      "list_conversations",
      { offset: 0, limit: 2 },
      {
        entries: [
          {
            id: chatId,
            title: "Workshop invitation",
            revision: 4,
            lastUserMessageAt: 1781099400000,
          },
        ],
        nextOffset: null,
        total: 1,
      },
    ),
    call(
      "read_conversation",
      { conversationId: chatId, recordRevision: 4, limit: 4096 },
      {
        text: retained,
        recordRevision: 4,
        offset: 0,
        nextOffset: null,
        totalBytes: new TextEncoder().encode(retained).byteLength,
      },
    ),
    call("open_conversation", { conversationId: chatId }, { changed: true }),
    call(
      "inspect_workspace_layout",
      {},
      {
        activeTabId: "tab-workshop",
        tabs: [
          {
            id: "tab-workshop",
            title: "Workshop invitation",
            activePaneId: "pane-chat",
            maximizedPaneId: null,
            panes: [
              {
                id: "pane-chat",
                title: "Workshop invitation",
                canGoBack: false,
                canGoForward: false,
              },
            ],
          },
        ],
      },
    ),
    call(
      "change_workspace_layout",
      {
        change: {
          action: "rename_tab",
          tabId: "tab-workshop",
          name: "Autumn workshop",
        },
      },
      { changed: true, status: "applied" },
    ),
    call("open_view", { viewId: "files" }, { changed: true }),
    call(
      "reveal_content",
      { viewId: "files", contentId: outline },
      { changed: true },
    ),
    call(
      "start_chat",
      {
        prompt:
          "Draft a two-sentence reminder for the autumn workshop. Do not send it.",
      },
      { conversationId: newChatId, started: true, opened: true },
    ),
    call(
      "read_keyboard_shortcuts",
      {},
      {
        platform: "macos",
        configuration: config,
        defaults: { [action]: { macos: "Meta+N", windows: "Control+N" } },
        pluginDefaults: [],
      },
    ),
    call(
      "update_keyboard_shortcut",
      {
        action,
        expectedRevision: null,
        change: { kind: "set", keys: "Meta+Shift+Y" },
      },
      { platform: "macos", configuration: updated },
    ),
    {
      ...message(
        "answer",
        "I renamed the tab, opened the outline and started a separate chat for the reminder. The New Chat shortcut is now Command–Shift–Y.",
      ),
      answer: true,
    },
  ];
}

function plugins(): Event[] {
  const checkId = "check-45f772";
  const skillId = `${pluginId}/skills/status-report.md`;
  const checkTarget = { pluginId, revision };
  const checkArgs = {
    changes: [{ pluginId, revision }],
    checks: [
      {
        pluginId,
        script:
          "const tool = plugin.tools.find((entry) => entry.name === 'sendStatusReport');\nassert.ok(tool);",
      },
    ],
  };
  return [
    message(
      "request",
      "Update my status-report plugin. Check that its sending tool is still registered, then activate the change. Start a separate chat to review the report format.",
      "user",
    ),
    call(
      "inspect_plugin",
      { operation: "files", pluginId },
      {
        kind: "files",
        files: [
          { path: "plugin.json", isDirectory: false },
          { path: "service.js", isDirectory: false },
        ],
      },
    ),
    call(
      "read_plugin_design",
      { resource: "voice" },
      "# Voice\n\nSay what changed in plain language. Use the label people see for the next action. A failed action should say what the person can still do.",
      { resultFormat: "prose" },
    ),
    call(
      "read_plugin_development",
      { resource: "service-host" },
      "# Invocation services\n\nChoose the host API for the work being done. Use the invocation’s synthetic fixtures when testing. A service can return text and image content, along with structured details.",
      { resultFormat: "prose" },
    ),
    call(
      "load_plugin_skill",
      { id: skillId },
      { skillId, runId: "run-24", digest: "33".repeat(32) },
    ),
    call(
      "start_plugin_development",
      {
        pluginId,
        assignment:
          "Review the status-report format in a separate chat. Do not send a report.",
      },
      {
        ready: true,
        started: true,
        conversation: {
          id: newChatId,
          title: "Review status-report format",
          revision: 1,
        },
      },
    ),
    call("enter_plugin_development", {}, { mode: "pluginDevelopment" }),
    call("check_plugin_changes", checkArgs, {
      checkId,
      passed: true,
      results: [{ pluginId, passed: true, assertions: 1, observations: [] }],
      checked: [checkTarget],
      publish: [checkTarget],
      images: [],
    }),
    call(
      "activate_plugin_changes",
      { checkId },
      {
        activated: true,
        publication: { status: "published", attempt: "publication-24" },
      },
    ),
    call(
      "inspect_plugin_changes",
      {},
      { status: "published", attempt: "publication-24" },
    ),
    {
      ...message(
        "answer",
        "The check passed, and the change is active. I started a separate chat for the format review.",
      ),
      answer: true,
    },
    message(
      "send-request",
      "Send Casey the status report: The room is booked and the materials are ready.",
      "user",
    ),
    call(
      "plugin_1b19f884c467e825_sendStatusReport",
      {
        recipient: "casey@example.com",
        body: "The room is booked and the materials are ready.",
      },
      "No matching Gmail account can send email. Check the sender and the account’s permissions.",
      {
        state: "error",
        pluginName: "Gmail status report",
        resultFormat: "prose",
      },
    ),
    {
      ...message(
        "send-answer",
        "The report wasn’t sent. The connected account doesn’t have permission to send it.",
      ),
      answer: true,
    },
  ];
}

function questions(complete: boolean): Event[] {
  const markdown =
    "# Working method\n\nKeep one outline for the workshop. Keep materials and the room setup in a separate preparation note.";
  const scope = {
    sourceDescription: "Workshop notes",
    fresh: false,
    intent: "keep",
    description: "Keep the outline and preparation note separate.",
  };
  const prompt = "Which note should hold the materials list?";
  const suggestions = [
    { id: "outline", label: "Use the workshop outline" },
    { id: "preparation", label: "Use the preparation note" },
  ];
  return [
    message(
      "request",
      "Propose a simple way to organize the workshop notes, then ask where the materials list should go.",
      "user",
    ),
    message(
      "proposal",
      "Keep one outline for the workshop. Use a separate preparation note for materials and setup.",
    ),
    call(
      "propose_working_method",
      { markdown, openPoints: ["Choose where to list materials."], scope },
      {
        proposed: true,
        savedAsInstructions: false,
        proposedMarkdown: markdown,
        proposedScope: scope,
        instructionBase: null,
        openPoints: ["Choose where to list materials."],
      },
    ),
    call(
      "ask_question",
      {
        prompt,
        suggestions: [
          { id: "note", label: suggestions[0].label },
          { id: "note", label: suggestions[1].label },
        ],
      },
      { error: "This answer is not valid." },
      { state: "error" },
    ),
    ...(complete
      ? [
          {
            kind: "question",
            id: "example-materials-question",
            text: prompt,
            status: "pending",
            options: suggestions,
          } as const satisfies Event,
        ]
      : []),
  ];
}

export function toolCallFixture(
  example: ToolCallExample,
  complete: boolean,
): Event[] {
  switch (example) {
    case "tools-files":
      return files();
    case "tools-changes":
      return changes();
    case "tools-web-shell":
      return webShell();
    case "tools-navigation":
      return navigation();
    case "tools-plugins":
      return plugins();
    case "tools-questions":
      return questions(complete);
  }
}
