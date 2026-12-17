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
    { id: "plugin-1", kind: "plugin", name: "Example plugin" },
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
  await fold?.trigger("click");
  expect(dialog.text()).toContain("One");
  expect(dialog.text()).not.toMatch(/Keep both|Apply|Activate/);
  expect(invoke).toHaveBeenNthCalledWith(2, "workspace_sync_conflict_compare", {
    scope: "workspace",
    token: offer.token,
    itemId: "text-1",
  });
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
  reply(
    "plugin-1",
    { kind: "plugin", version: "2.0.0", revision: "left-revision" },
    { kind: "plugin", version: "2.0.0", revision: "right-revision" },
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
  await wrapper
    .get('button[aria-label="Compare versions of Example plugin"]')
    .trigger("click");
  await flushPromises();
  const dialog = wrapper.get("dialog[open]");
  expect(dialog.text()).toContain("Version: 2.0.0");
  expect(dialog.findAll("details[open]")).toHaveLength(0);
  expect(dialog.findAll("details").map((entry) => entry.text())).toEqual([
    "Technical detailsSource revision: left-revision",
    "Technical detailsSource revision: right-revision",
  ]);
  expect(dialog.text()).not.toMatch(/Apply|Activate/);
  wrapper.unmount();
});

it.each(["local", "incoming"] as const)(
  "binds the %s source choice to the reviewed offer and reports failed installation",
  async (side) => {
    vi.mocked(invoke)
      .mockResolvedValueOnce(offer)
      .mockResolvedValueOnce({
        bindingId: offer.bindingId,
        itemId: "plugin-1",
        token: offer.token,
        local: { kind: "plugin", version: null, revision: "a" },
        incoming: { kind: "plugin", version: null, revision: "b" },
        source: { changedCount: 1, changedPaths: ["views/Board.vue"] },
      })
      .mockRejectedValueOnce(new Error());
    const wrapper = view();
    await flushPromises();
    await wrapper
      .get('button[aria-label="Compare versions of Example plugin"]')
      .trigger("click");
    await flushPromises();
    const dialog = wrapper.get("dialog[open]");
    expect(dialog.text()).toContain("views/Board.vue");
    expect(dialog.text()).not.toContain("Version: null");
    const button =
      side === "local" ? "Use this device’s source" : "Use the synced source";
    await dialog
      .findAll("button")
      .find((b) => b.text() === button)!
      .trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenLastCalledWith("workspace_sync_choose_source", {
      scope: "workspace",
      token: offer.token,
      itemId: "plugin-1",
      side,
    });
    expect(wrapper.get("dialog[open]").text()).toContain(
      "could not confirm the selected source",
    );
    wrapper.unmount();
  },
);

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

it("leaves paused synchronization alone and shows no Compare action without an offer", async () => {
  const paused = view("paused");
  await flushPromises();
  expect(invoke).not.toHaveBeenCalled();
  paused.unmount();
  vi.mocked(invoke).mockResolvedValueOnce(null);
  const wrapper = view();
  await flushPromises();
  expect(wrapper.text()).not.toContain("Compare versions");
  wrapper.unmount();
});
