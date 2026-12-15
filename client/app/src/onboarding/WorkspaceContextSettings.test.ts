import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { ref, type Ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { initialFormats, setPreferences } from "@situate/localization";
import {
  filesRequest,
  type FilesSnapshot,
  type FilesReply,
} from "../files/api";
import { releaseWorkspace, workspaceSession } from "../files/sessions";
import FileEditor from "../files/FileEditor.vue";
import RenderedFile from "../files/RenderedFile.vue";
import { paneVisibility } from "../layout/pane-visibility";
import type {
  WorkspaceContextChat,
  WorkspaceDocument,
} from "../settings/workspace-context";
import WorkspaceContextSettings from "./WorkspaceContextSettings.vue";

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: vi.fn(),
}));
vi.mock("../files/api", async (original) => ({
  ...(await original<typeof import("../files/api")>()),
  filesRequest: vi.fn(),
}));
const files = vi.mocked(filesRequest);
const scope = "garden";
const about = ".situate-context-12345678-1234-4567-89ab-123456789abc.md";
const method = ".situate/working-method.md";
const file = (path: string, text: string) => ({
  path,
  version: { text, revision: "v1" },
  html: text,
  issues: [],
});
const snapshot = (changes: Partial<FilesSnapshot> = {}): FilesReply => ({
  status: "ok",
  snapshot: {
    writable: true,
    reason: null,
    entries: [],
    drafts: [],
    ...changes,
  },
});
function load(
  description?: string,
  rules?: string,
  changes?: Partial<FilesSnapshot>,
) {
  files.mockResolvedValueOnce(snapshot(changes));
  for (const [path, text] of [
    [about, description],
    [method, rules],
  ] as const) {
    files.mockResolvedValueOnce(
      text === undefined
        ? { status: "deleted" }
        : { status: "ok", document: file(path, text) },
    );
  }
}
function show(
  props: {
    scope?: string;
    focusDocument?: WorkspaceDocument;
    startChat?: (request: WorkspaceContextChat) => Promise<void>;
  } = {},
  visible?: Ref<boolean>,
) {
  return mount(WorkspaceContextSettings, {
    attachTo: document.body,
    props: { scope, ...props },
    global: {
      provide: visible ? { [paneVisibility]: visible } : {},
      stubs: { FileEditor: true, RenderedFile: true },
    },
  });
}
const create = '[aria-label="Create Working method"]';
const edit = '[aria-label="Edit source: About you"]';
const write = '[aria-label="Write in chat: Working method"]';

enableAutoUnmount(afterEach);
beforeEach(() => {
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
  setPreferences({ language: "en", formats: initialFormats("en") });
  vi.mocked(invoke).mockReset().mockResolvedValue(about);
  files.mockReset();
});
afterEach(() => releaseWorkspace(workspaceSession(scope)));

it("uses the external workspace identity without starting setup or initializing files", async () => {
  const provider = workspaceSession("ios:/Garden");
  try {
    provider.aboutPath = about;
    load("Garden notes", "Friday review");
    const wrapper = show({ scope: provider.id });
    await flushPromises();
    expect(invoke).not.toHaveBeenCalled();
    expect(files.mock.calls.map(([request]) => request.operation)).toEqual([
      "snapshot",
      "read",
      "read",
    ]);
    await wrapper.get(edit).trigger("click");
    expect(wrapper.getComponent(FileEditor).props("target")).toEqual({
      contentId: about,
    });
  } finally {
    releaseWorkspace(provider);
  }
});

it("defers a missing provider identity until creating About you", async () => {
  const provider = workspaceSession("ios:/Legacy");
  try {
    files
      .mockResolvedValueOnce(snapshot())
      .mockResolvedValueOnce({ status: "deleted" });
    const wrapper = show({ scope: provider.id });
    await flushPromises();
    expect(invoke).not.toHaveBeenCalled();
    expect(files).toHaveBeenLastCalledWith({
      workspaceId: provider.id,
      operation: "read",
      path: method,
    });
    files
      .mockResolvedValueOnce(snapshot())
      .mockResolvedValueOnce({ status: "saved", document: file(about, "") });
    await wrapper.get('[aria-label="Create About you"]').trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("workspace_context_document", {
      scope: provider.id,
    });
    expect(files).toHaveBeenLastCalledWith({
      workspaceId: provider.id,
      operation: "create",
      path: about,
      text: "",
    });
  } finally {
    releaseWorkspace(provider);
  }
});

it("focuses the requested document, follows preview links and reloads edits before returning focus", async () => {
  load("Garden notes");
  const wrapper = show({ focusDocument: "method" });
  await flushPromises();
  expect(document.activeElement?.textContent).toBe("Working method");
  expect(wrapper.text()).toContain("No working rules yet.");
  expect(wrapper.find(write).exists()).toBe(false);
  const preview = wrapper.getComponent(RenderedFile);
  expect(preview.props()).toMatchObject({ path: about, text: "Garden notes" });
  preview.vm.$emit("navigate", "notes.md");
  const linked = { kind: "view", viewId: "files", contentId: "notes.md" };
  expect(wrapper.emitted("navigate")).toEqual([[linked]]);
  await wrapper.setProps({ focusDocument: "about" });
  await flushPromises();
  expect(document.activeElement?.textContent).toBe("About you");
  await wrapper.get(edit).trigger("click");
  const editor = wrapper.getComponent(FileEditor);
  expect(editor.props()).toMatchObject({
    workspaceId: scope,
    target: { contentId: about },
    presentation: { mode: "source", treeOpen: false },
    documentOnly: { title: "About you" },
  });
  const self = { ...linked, contentId: about };
  editor.vm.$emit("navigate", self);
  await wrapper.vm.$nextTick();
  const reopened = wrapper.getComponent(FileEditor);
  expect(reopened.vm).not.toBe(editor.vm);
  const historical = { ...self, revision: "previous" };
  reopened.vm.$emit("navigate", historical);
  reopened.vm.$emit("navigate", linked);
  expect(wrapper.emitted("navigate")).toEqual([
    [linked],
    [historical],
    [linked],
  ]);
  load("Revised notes");
  reopened.vm.$emit("leave");
  await flushPromises();
  expect(wrapper.getComponent(RenderedFile).props("text")).toBe(
    "Revised notes",
  );
  expect(document.activeElement?.textContent).toBe("About you");
});

it("pins chat edits to visible content and treats whitespace as unwritten without creating files", async () => {
  load("Garden notes", "  \n");
  let finish!: () => void;
  const startChat = vi
    .fn()
    .mockReturnValueOnce(
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
    )
    .mockRejectedValueOnce(new Error("workspaceContext.openFailed"));
  const wrapper = show({ startChat });
  await flushPromises();
  expect(wrapper.findAllComponents(RenderedFile)).toHaveLength(1);
  await wrapper.get('[aria-label="Edit in chat: About you"]').trigger("click");
  expect(startChat).toHaveBeenCalledExactlyOnceWith({
    document: "about",
    expectedRevision: "v1",
  });
  expect(wrapper.get(write).attributes("disabled")).toBeDefined();
  await wrapper.get(edit).trigger("click");
  expect(wrapper.findComponent(FileEditor).exists()).toBe(false);
  finish();
  await flushPromises();
  await wrapper.get(write).trigger("click");
  await flushPromises();
  expect(startChat).toHaveBeenLastCalledWith({
    document: "method",
    expectedRevision: undefined,
  });
  expect(wrapper.get("dialog").text()).toContain(
    "workspace context couldn’t be opened",
  );
  await wrapper.get("dialog button").trigger("click");
  expect(wrapper.find("dialog").exists()).toBe(false);
  expect(wrapper.get(write).attributes("disabled")).toBeUndefined();
  expect(files).toHaveBeenCalledTimes(3);
});

it("creates an empty file only after rechecking the workspace and blocks chat during creation", async () => {
  load();
  const startChat = vi.fn();
  const wrapper = show({ startChat });
  await flushPromises();
  expect(wrapper.text()).toContain("No description yet.");
  let finish!: (result: FilesReply) => void;
  files.mockResolvedValueOnce(snapshot()).mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await wrapper.get(create).trigger("click");
  await flushPromises();
  expect(files).toHaveBeenNthCalledWith(4, {
    operation: "snapshot",
    workspaceId: scope,
  });
  expect(files).toHaveBeenLastCalledWith({
    operation: "create",
    path: method,
    text: "",
    workspaceId: scope,
  });
  expect(wrapper.get(create).attributes("disabled")).toBeDefined();
  await wrapper.get(write).trigger("click");
  expect(startChat).not.toHaveBeenCalled();
  finish({ status: "saved", document: file(method, "") });
  await flushPromises();
  expect(wrapper.getComponent(FileEditor).props("target")).toEqual({
    contentId: method,
  });
});

it.each([
  { entries: [{ path: method, isDirectory: false }] },
  { drafts: [{ path: method, text: "Unsaved rules", base: null }] },
])(
  "opens a newly discovered file or draft without overwriting it: %j",
  async (changes) => {
    load();
    const wrapper = show();
    await flushPromises();
    files.mockResolvedValueOnce(snapshot(changes));
    await wrapper.get(create).trigger("click");
    await flushPromises();
    expect(wrapper.getComponent(FileEditor).props("target")).toEqual({
      contentId: method,
    });
    expect(files).toHaveBeenCalledTimes(4);
  },
);

it("keeps creation available after a failed refresh or rejected create", async () => {
  load();
  const wrapper = show();
  await flushPromises();
  files
    .mockRejectedValueOnce(new Error("files.theFileCouldNotBeRead"))
    .mockResolvedValueOnce(snapshot())
    .mockResolvedValueOnce({ status: "changed" })
    .mockResolvedValueOnce(snapshot())
    .mockResolvedValueOnce({
      status: "ok",
      message: "native.files.provider.readOnly",
    });
  for (const message of [
    "The file could not be read",
    "change to your workspace context couldn’t be confirmed",
    "read-only",
  ]) {
    await wrapper.get(create).trigger("click");
    await flushPromises();
    expect(wrapper.get("dialog").text()).toContain(message);
    expect(wrapper.findComponent(FileEditor).exists()).toBe(false);
    await wrapper.get("dialog button").trigger("click");
    expect(wrapper.get(create).attributes("disabled")).toBeUndefined();
  }
});

it.each([
  [null, "read-only"],
  ["files.theFileCouldNotBeRead", "The file could not be read"],
] as const)(
  "reports a read-only workspace with reason %s without creating a file",
  async (reason, message) => {
    load(undefined, undefined, { writable: false, reason });
    const wrapper = show();
    await flushPromises();
    await wrapper.get(create).trigger("click");
    expect(wrapper.get("dialog").text()).toContain(message);
    expect(files).toHaveBeenCalledTimes(3);
  },
);

it("retries an unavailable workspace and preserves the last preview if a later refresh fails", async () => {
  const visible = ref(false);
  files.mockRejectedValueOnce(new Error("files.theFileCouldNotBeRead"));
  const wrapper = show({}, visible);
  expect(invoke).not.toHaveBeenCalled();
  visible.value = true;
  await flushPromises();
  expect(wrapper.get("dialog").text()).toContain("The file could not be read");
  await wrapper.get("dialog button").trigger("click");
  expect(wrapper.get('[role="region"]').text()).toContain(
    "workspace context couldn’t be opened",
  );
  load("My notes");
  await wrapper.get('[role="region"] button').trigger("click");
  await flushPromises();
  visible.value = false;
  await wrapper.vm.$nextTick();
  files.mockRejectedValueOnce(new Error("files.theFileCouldNotBeRead"));
  visible.value = true;
  await flushPromises();
  expect(wrapper.get("dialog").text()).toContain("The file could not be read");
  expect(wrapper.getComponent(RenderedFile).props("text")).toBe("My notes");
  expect(invoke).toHaveBeenCalledTimes(1);
});

it.each([about, "invalid.md"])(
  "ignores a late path lookup after reopening the pane: %s",
  async (path) => {
    const visible = ref(true);
    let finish!: (path: string) => void;
    vi.mocked(invoke).mockReturnValueOnce(
      new Promise<string>((resolve) => {
        finish = resolve;
      }),
    );
    const wrapper = show({}, visible);
    visible.value = false;
    await wrapper.vm.$nextTick();
    load("Current description");
    visible.value = true;
    await flushPromises();
    expect(wrapper.getComponent(RenderedFile).props("text")).toBe(
      "Current description",
    );
    finish(path);
    await flushPromises();
    expect(files).toHaveBeenCalledTimes(3);
    expect(wrapper.find("dialog").exists()).toBe(false);
    expect(wrapper.getComponent(RenderedFile).props("text")).toBe(
      "Current description",
    );
  },
);

it("starts a chat for missing rules without creating an empty file", async () => {
  load();
  const startChat = vi.fn().mockResolvedValue(undefined);
  const wrapper = show({ startChat });
  await flushPromises();
  await wrapper.get(write).trigger("click");
  await flushPromises();
  expect(startChat).toHaveBeenCalledExactlyOnceWith({
    document: "method",
    expectedRevision: undefined,
  });
  expect(files.mock.calls.map(([request]) => request.operation)).toEqual([
    "snapshot",
    "read",
    "read",
  ]);
  expect(wrapper.get(create).attributes("disabled")).toBeUndefined();
});

it("abandons creation when the pane is hidden during the file check", async () => {
  const visible = ref(true);
  load();
  const wrapper = show({}, visible);
  await flushPromises();
  let finish!: (result: FilesReply) => void;
  files.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await wrapper.get(create).trigger("click");
  await flushPromises();
  visible.value = false;
  finish(snapshot());
  await flushPromises();
  expect(files).toHaveBeenCalledTimes(4);
  expect(wrapper.findComponent(FileEditor).exists()).toBe(false);
});
