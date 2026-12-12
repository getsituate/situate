import { beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { initialFormats, setPreferences } from "@situate/localization";
import { request, workspaceSession } from "../files/sessions";
import {
  createWorkspaceContextChat,
  readWorkspaceDocument,
  resolveWorkspaceContextPath,
  workspaceReferenceLabel,
} from "./workspace-context";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../files/sessions", async (original) => ({
  ...(await original<typeof import("../files/sessions")>()),
  request: vi.fn(),
}));
const about = ".situate-context-12345678-1234-4567-89ab-123456789abc.md";
const method = ".situate/working-method.md";
const session = workspaceSession("garden");
const file = {
  path: about,
  version: { text: "Notes", revision: "v1" },
  html: "Notes",
  issues: [],
};

beforeEach(() => {
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
  setPreferences({ language: "en", formats: initialFormats("en") });
});

it("labels only workspace documents and resolves the workspace-specific description", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(about);
  await expect(resolveWorkspaceContextPath("garden")).resolves.toBe(about);
  expect(invoke).toHaveBeenCalledExactlyOnceWith("workspace_context_document", {
    scope: "garden",
  });
  expect(workspaceReferenceLabel(about, about)).toBe("About you");
  expect(workspaceReferenceLabel(method, about)).toBe("Working method");
  expect(workspaceReferenceLabel("notes/working-method.md", about)).toBe(
    "notes/working-method.md",
  );
});

it.each([null, method, "notes.md"])(
  "rejects an invalid description path: %j",
  async (path) => {
    vi.mocked(invoke).mockResolvedValueOnce(path);
    await expect(resolveWorkspaceContextPath("garden")).rejects.toThrow(
      "workspaceContext.openFailed",
    );
  },
);

it("distinguishes a missing file from an unreadable or mismatched document", async () => {
  vi.mocked(request)
    .mockResolvedValueOnce({ status: "ok", document: file })
    .mockResolvedValueOnce({ status: "deleted" })
    .mockResolvedValueOnce({ status: "ok", document: file })
    .mockResolvedValueOnce({ status: "changed" })
    .mockResolvedValueOnce({ status: "ok", message: "files.fileIsBinary" });
  await expect(readWorkspaceDocument(session, about)).resolves.toEqual(file);
  expect(request).toHaveBeenCalledWith(session, {
    operation: "read",
    path: about,
  });
  await expect(readWorkspaceDocument(session, method)).resolves.toBeNull();
  for (const path of [method, about]) {
    await expect(readWorkspaceDocument(session, path)).rejects.toThrow(
      "files.theFileCouldNotBeRead",
    );
  }
  await expect(readWorkspaceDocument(session, about)).rejects.toThrow(
    "files.fileIsBinary",
  );
});

it("pins edits to the displayed revision but omits the revision for a new draft", async () => {
  vi.mocked(invoke)
    .mockResolvedValueOnce("edit")
    .mockResolvedValueOnce("write");
  await expect(
    createWorkspaceContextChat("garden", {
      document: "about",
      expectedRevision: "v1",
    }),
  ).resolves.toBe("edit");
  await expect(
    createWorkspaceContextChat("garden", { document: "method" }),
  ).resolves.toBe("write");
  expect(vi.mocked(invoke).mock.calls).toStrictEqual([
    [
      "workspace_context_chat_draft",
      {
        scope: "garden",
        document: "about",
        title: "About you",
        expectedRevision: "v1",
      },
    ],
    [
      "workspace_context_chat_draft",
      { scope: "garden", document: "method", title: "Working method" },
    ],
  ]);
});

it.each([null, ""])(
  "rejects a draft without a usable conversation ID: %j",
  async (id) => {
    vi.mocked(invoke).mockResolvedValueOnce(id);
    await expect(
      createWorkspaceContextChat("garden", { document: "about" }),
    ).rejects.toThrow("ai.conversationCouldNotBeCreated");
  },
);
