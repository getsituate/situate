import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { initialFormats, setPreferences } from "@situate/localization";
import SyncExchangeSettings from "./SyncExchangeSettings.vue";
import type { ConflictComparison, ConflictOffer } from "./conflict-review";
import type { ExchangeStatus } from "./exchange-status";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
let offerChanged: (scope: string) => void;
const offer: ConflictOffer = {
  bindingId: "binding",
  token: "offer-one",
  items: [
    { id: "text-1", kind: "text", name: "Notes.md" },
    { id: "binary-1", kind: "binary", name: "Sketch.png" },
  ],
};
const exchange: ExchangeStatus = {
  bindingId: offer.bindingId,
  phase: "reconciliationRequired",
  checkId: 1,
  lastIntegratedAt: null,
  knownPending: true,
};
function view(phase = exchange.phase) {
  return mount(SyncExchangeSettings, {
    props: {
      scope: "workspace",
      workspaceName: "Example",
      exchange: { ...exchange, phase },
    },
  });
}
function reply(
  itemId: string,
  local: ConflictComparison["local"],
  incoming: ConflictComparison["incoming"],
) {
  vi.mocked(invoke).mockResolvedValueOnce({
    bindingId: offer.bindingId,
    token: offer.token,
    itemId,
    local,
    incoming,
  });
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    offerChanged = (scope) => handler({ event, id: 1, payload: { scope } });
    return () => {};
  });
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
  setPreferences({ language: "en", formats: initialFormats("en") });
  vi.spyOn(HTMLDialogElement.prototype, "showModal").mockImplementation(
    function (this: HTMLDialogElement) {
      this.open = true;
    },
  );
  vi.spyOn(HTMLDialogElement.prototype, "close").mockImplementation(function (
    this: HTMLDialogElement,
  ) {
    this.open = false;
  });
});
afterEach(() => {
  vi.restoreAllMocks();
});

it("opens retained changes from the notice without making a sync decision", async () => {
  const wrapper = view("quiet");
  await wrapper.setProps({
    exchange: {
      ...exchange,
      phase: "quiet",
      conflictNoticeId: "notice",
      preservedFiles: [
        { kind: "plugin", name: "Garden", copy: "garden-copy" },
        { kind: "conversation", title: "Plants", copy: "chat-copy" },
        { kind: "file", primary: "Beds.md", copy: "Beds (Conflict copy).md" },
        { kind: "savedEdit", copy: "Plans (Conflict copy).md" },
        { kind: "conversation", title: "", copy: "draft-copy" },
      ],
    },
  });
  expect(wrapper.get(".conflict-notice").text()).toContain(
    "Conflict copies saved: 5",
  );
  const actions = wrapper.findAll(".conflict-notice li button");
  expect(actions[0]!.text()).toContain("Garden (conflict copy)");
  expect(actions[1]!.text()).toContain("Plants");
  expect(actions[3]!.text()).toBe("Plans (Conflict copy).md");
  expect(actions[4]!.text()).toBe("Open the other chat: New chat");
  for (const action of actions) await action.trigger("click");
  expect(wrapper.emitted("navigate")).toEqual([
    [{ kind: "view", viewId: "plugins", contentId: "garden-copy" }],
    [{ kind: "conversation", conversationId: "chat-copy" }],
    [{ kind: "view", viewId: "files", contentId: "Beds (Conflict copy).md" }],
    [{ kind: "view", viewId: "files", contentId: "Plans (Conflict copy).md" }],
    [{ kind: "conversation", conversationId: "draft-copy" }],
  ]);
  expect(wrapper.find(".conflict-notice").exists()).toBe(true);
  wrapper.unmount();
});

it("opens the copied draft without reading or activating installed code", async () => {
  const wrapper = view("quiet");
  const entry = {
    kind: "pluginDraft",
    name: "Garden",
    plugin: "garden-copy",
    copy: "draft-copy",
  } as const;
  await wrapper.setProps({
    exchange: {
      ...exchange,
      phase: "quiet",
      conflictNoticeId: "notice",
      preservedFiles: [entry],
    },
  });
  vi.mocked(invoke)
    .mockResolvedValueOnce({ files: [{ path: "work.md", isDirectory: false }] })
    .mockResolvedValueOnce({ text: "Saved draft" });
  const link = wrapper.get(".conflict-notice li button");
  expect(link.text()).toContain("Garden (draft copy)");
  await link.trigger("click");
  await vi.waitFor(() =>
    expect(wrapper.find('[aria-description="work.md"]').exists()).toBe(true),
  );
  await wrapper.get('[aria-description="work.md"]').trigger("click");
  await flushPromises();
  expect(wrapper.get(".code-source").text()).toBe("Saved draft");
  expect(vi.mocked(invoke).mock.calls).toEqual(
    ["files", "read"].map((operation) => [
      "plugins_source",
      {
        scope: "workspace",
        draftId: "draft-copy",
        request: {
          operation,
          pluginId: "garden-copy",
          ...(operation === "read" ? { path: "work.md" } : {}),
        },
      },
    ]),
  );
  await wrapper.setProps({ scope: "other" });
  expect(wrapper.find(".code-source").exists()).toBe(false);
  wrapper.unmount();
});

it("restores the notice when dismissal fails without affecting synchronization", async () => {
  const wrapper = view("quiet");
  await wrapper.setProps({
    exchange: {
      ...exchange,
      phase: "quiet",
      conflictNoticeId: "first",
      preservedFiles: [
        { primary: "Garden.md", copy: "Garden (Conflict copy).md" },
      ],
    },
  });
  let fail!: (error: Error) => void;
  vi.mocked(invoke).mockReturnValueOnce(
    new Promise((_, reject) => {
      fail = reject;
    }),
  );
  const dismiss = 'button[aria-label="Dismiss conflict copy notice"]';
  await wrapper.get(dismiss).trigger("click");
  expect(wrapper.find(dismiss).exists()).toBe(false);
  expect(invoke).toHaveBeenCalledWith("workspace_sync_runtime", {
    scope: "workspace",
    request: { action: "dismissConflictNotice", id: "first" },
  });
  fail(new Error());
  await flushPromises();
  expect(wrapper.find(dismiss).exists()).toBe(true);
  expect(wrapper.get("dialog[open]").text()).toContain(
    "Could not dismiss the notice",
  );
  wrapper.unmount();
});

it("opens an exact text comparison and expands unchanged text without mutation controls", async () => {
  const shared = "One\nTwo\nThree\nFour\nFive\nSix\nSeven\n";
  vi.mocked(invoke).mockResolvedValueOnce(offer);
  reply(
    "text-1",
    { kind: "text", path: "Notes.md", text: shared + "Original\n" },
    { kind: "text", path: "Moved/Notes.md", text: shared + "Incoming" },
  );
  const wrapper = view();
  await flushPromises();
  await wrapper
    .get('button[aria-label="Compare versions of Notes.md"]')
    .trigger("click");
  await flushPromises();
  const dialog = wrapper.get("dialog[open]");
  expect(dialog.text()).toContain("Moved/Notes.md");
  expect(dialog.text()).toContain("Original");
  expect(dialog.text()).toContain("No line break at end of file");
  expect(dialog.text()).not.toContain("One");
  const fold = dialog
    .findAll("button")
    .find((button) => button.text() === "Show unchanged lines (4)");
  await fold!.trigger("click");
  expect(dialog.text()).toContain("One");
  await fold!.trigger("click");
  expect(dialog.text()).not.toContain("One");
  expect(dialog.text()).not.toMatch(/Keep both|Apply|Activate/);
  expect(invoke).toHaveBeenNthCalledWith(2, "workspace_sync_conflict_compare", {
    scope: "workspace",
    token: offer.token,
    itemId: "text-1",
  });
  wrapper.unmount();
});

it("navigates uneven edits and keeps the visible row in place when resizing", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(offer);
  reply(
    "text-1",
    { kind: "text", path: "Notes.md", text: "Draft\nExtra\nShared\nOld\n" },
    { kind: "text", path: "Notes.md", text: "Final\nShared\nNew\nAdded\n" },
  );
  const wrapper = view();
  await flushPromises();
  await wrapper
    .get('button[aria-label="Compare versions of Notes.md"]')
    .trigger("click");
  await flushPromises();
  const dialog = wrapper.get("dialog[open]");
  expect(dialog.get("[data-dialog-help]").text()).toBe("Notes.md");
  expect(
    dialog
      .findAll("tbody tr")
      .map((row) => row.findAll("td").map((cell) => cell.text())),
  ).toEqual([
    ["1Draft", "1Final"],
    ["2Extra", ""],
    ["3Shared", "2Shared"],
    ["4Old", "3New"],
    ["", "4Added"],
  ]);
  const scroll = dialog.get('[role="region"]');
  const rows = dialog.findAll("tbody tr");
  Object.defineProperties(scroll.element, {
    clientHeight: { value: 40 },
    scrollHeight: { value: 100 },
  });
  vi.spyOn(scroll.element, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 0, 100, 40),
  );
  rows.forEach((row, index) => {
    vi.spyOn(row.element, "getBoundingClientRect").mockImplementation(() => {
      const firstHeight = dialog.classes().includes("wide-dialog") ? 10 : 20;
      const top = index === 0 ? 0 : firstHeight + (index - 1) * 20;
      return new DOMRect(
        0,
        top - scroll.element.scrollTop,
        100,
        index === 0 ? firstHeight : 20,
      );
    });
  });
  const previous = dialog.get('[aria-label="Previous change"]');
  const next = dialog.get('[aria-label="Next change"]');
  expect(previous.attributes("disabled")).toBeDefined();
  await next.trigger("click");
  expect(scroll.element.scrollTop).toBe(60);
  await scroll.trigger("scroll");
  expect(dialog.get('[role="status"]').text()).toBe("Change 2 of 2");
  expect(next.attributes("disabled")).toBeDefined();
  await previous.trigger("click");
  expect(scroll.element.scrollTop).toBe(0);
  scroll.element.scrollTop = 60;
  await scroll.trigger("scroll");
  expect(dialog.get('[role="status"]').text()).toBe("Change 2 of 2");
  scroll.element.scrollTop = 25;
  await scroll.trigger("scroll");
  expect(dialog.get('[role="status"]').text()).toBe("Change 1 of 2");
  await dialog.get('[aria-label="Enlarge comparison"]').trigger("click");
  expect(scroll.element.scrollTop).toBe(15);
  await dialog.get('[aria-label="Restore comparison size"]').trigger("click");
  expect(scroll.element.scrollTop).toBe(25);
  wrapper.unmount();
});

it.each([
  ["absent", "Not present in this version"],
  ["unproven", "couldn’t tell whether these are versions of the same file"],
] as const)(
  "keeps readable local text alongside an %s incoming version",
  async (kind, message) => {
    vi.mocked(invoke).mockResolvedValueOnce(offer);
    reply(
      "text-1",
      { kind: "text", path: "Notes.md", text: "Keep me" },
      { kind },
    );
    const wrapper = view();
    await flushPromises();
    await wrapper
      .get('button[aria-label="Compare versions of Notes.md"]')
      .trigger("click");
    await flushPromises();
    const dialog = wrapper.get("dialog[open]");
    expect(dialog.get('[aria-label="This device"] pre').text()).toBe("Keep me");
    expect(dialog.get('[aria-label="From sync"]').text()).toContain(message);
    expect(dialog.find("table").exists()).toBe(false);
    wrapper.unmount();
  },
);

it("distinguishes unavailable previews from missing files and scales each size independently", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(offer);
  reply(
    "binary-1",
    {
      kind: "binary",
      path: "Sketch.png",
      byteLength: 12560,
      revision: "original",
    },
    { kind: "previewUnavailable", path: "Sketch.png", byteLength: 1540000 },
  );
  const wrapper = view();
  await flushPromises();
  await wrapper
    .get('button[aria-label="Compare versions of Sketch.png"]')
    .trigger("click");
  await flushPromises();
  const dialog = wrapper.get("dialog[open]");
  expect(dialog.get('[aria-label="This device"]').text()).toContain("12.6 kB");
  const incoming = dialog.get('[aria-label="From sync"]');
  expect(incoming.text()).toContain("1.5 MB");
  expect(incoming.text()).toContain("Preview unavailable");
  expect(incoming.find("details").exists()).toBe(false);
  wrapper.unmount();
});

it("shows readable file sizes and leaves revision IDs under technical details", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(offer);
  reply(
    "binary-1",
    {
      kind: "binary",
      path: "Sketch.png",
      byteLength: 204,
      revision: "first-blob",
    },
    {
      kind: "binary",
      path: "Sketch.png",
      byteLength: 204,
      revision: "second-blob",
    },
  );
  const wrapper = view();
  await flushPromises();
  await wrapper
    .get('button[aria-label="Compare versions of Sketch.png"]')
    .trigger("click");
  await flushPromises();
  const binary = wrapper.get("dialog[open]");
  expect(binary.text()).toContain("204 B");
  expect(binary.findAll("details[open]")).toHaveLength(0);
  expect(binary.findAll("details").map((entry) => entry.text())).toEqual([
    "Technical detailsFile revision: first-blob",
    "Technical detailsFile revision: second-blob",
  ]);
  await wrapper
    .get("dialog[open]")
    .findAll("button")
    .find((button) => button.text() === "Close")
    ?.trigger("click");
  wrapper.unmount();
});

it("does not display a comparison that answers with a different token", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(offer).mockResolvedValueOnce({
    bindingId: offer.bindingId,
    itemId: "text-1",
    token: "new-token",
  });
  const wrapper = view();
  await flushPromises();
  await wrapper
    .get('button[aria-label="Compare versions of Notes.md"]')
    .trigger("click");
  await flushPromises();
  expect(wrapper.get("dialog[open]").text()).toContain(
    "These versions could not be compared",
  );
  expect(wrapper.find(".conflict-dialog").exists()).toBe(false);
  wrapper.unmount();
});

it("rejects an in-flight comparison superseded by a new offer and allows a fresh comparison", async () => {
  let finish!: () => void;
  const local = { kind: "text", path: "Notes.md", text: "Draft" };
  vi.mocked(invoke)
    .mockResolvedValueOnce(offer)
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finish = () =>
          resolve({
            bindingId: offer.bindingId,
            token: offer.token,
            itemId: "text-1",
            local,
            incoming: { ...local, text: "Outdated" },
          });
      }),
    )
    .mockResolvedValueOnce({ ...offer, token: "second" });
  const wrapper = view();
  await flushPromises();
  const compare = wrapper.get(
    'button[aria-label="Compare versions of Notes.md"]',
  );
  await compare.trigger("click");
  expect(compare.attributes("disabled")).toBeDefined();
  offerChanged("workspace");
  await flushPromises();
  finish();
  await flushPromises();
  expect(wrapper.text()).not.toContain("Outdated");
  expect(wrapper.get('[role="alert"]').text()).toContain(
    "could not be compared",
  );
  await wrapper.get("dialog[open] button").trigger("click");
  vi.mocked(invoke).mockResolvedValueOnce({
    bindingId: offer.bindingId,
    token: "second",
    itemId: "text-1",
    local,
    incoming: { ...local, text: "Current" },
  });
  await compare.trigger("click");
  await flushPromises();
  expect(wrapper.get("dialog[open]").text()).toContain("Current");
  expect(invoke).toHaveBeenLastCalledWith("workspace_sync_conflict_compare", {
    scope: "workspace",
    token: "second",
    itemId: "text-1",
  });
  wrapper.unmount();
});

it("discards a displayed comparison when a newer offer replaces it", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(offer);
  reply(
    "text-1",
    { kind: "text", path: "Notes.md", text: "old local" },
    { kind: "text", path: "Notes.md", text: "old incoming" },
  );
  const wrapper = view();
  await flushPromises();
  await wrapper
    .get('button[aria-label="Compare versions of Notes.md"]')
    .trigger("click");
  await flushPromises();
  expect(wrapper.get("dialog[open]").text()).toContain("old incoming");
  offerChanged("another-workspace");
  await flushPromises();
  expect(wrapper.get("dialog[open]").text()).toContain("old incoming");
  vi.mocked(invoke).mockResolvedValueOnce({ ...offer, token: "offer-two" });
  offerChanged("workspace");
  await flushPromises();
  expect(wrapper.find("dialog[open]").exists()).toBe(false);
  expect(wrapper.text()).not.toContain("old incoming");
  wrapper.unmount();
});

it("can reload a failed comparison list without leaving settings", async () => {
  vi.mocked(invoke)
    .mockRejectedValueOnce(new Error())
    .mockResolvedValueOnce(offer);
  const wrapper = view();
  await flushPromises();
  expect(wrapper.text()).toContain("The comparison is unavailable");
  expect(wrapper.text()).not.toContain("Changes need review");
  offerChanged("workspace");
  await flushPromises();
  expect(wrapper.text()).toContain("Compare versions");
  expect(wrapper.text()).toContain("Changes need review");
  wrapper.unmount();
});

it("leaves paused synchronization alone and shows no Compare action without an offer", async () => {
  const paused = view("paused");
  await flushPromises();
  expect(invoke).not.toHaveBeenCalled();
  paused.unmount();
  vi.mocked(invoke).mockResolvedValueOnce(null);
  const wrapper = view();
  await flushPromises();
  expect(wrapper.text()).not.toContain("Compare versions");
  expect(wrapper.text()).not.toContain("Changes need review");
  expect(wrapper.text()).toContain("Check again");
  expect(wrapper.text()).toContain("Disconnect this folder");
  wrapper.unmount();
});
