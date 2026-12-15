import { beforeEach, afterEach, expect, test, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { dictationSound, setRecording } from "../sounds/runtime";
vi.mock("../sounds/runtime", () => ({
  dictationSound: vi.fn(),
  setRecording: vi.fn(),
}));
import { flushPromises, mount } from "@vue/test-utils";
import DictationSettings from "./DictationSettings.vue";
import { dictateDraft, type DictationDraft } from "./draft";
import {
  confirmation,
  dictation,
  dictationLevel,
  refreshDictation,
  confirmDiscardDictation,
  initializeDictation,
  startDictation,
  stopDictationListeners,
} from "./runtime";
const events = vi.hoisted(
  () => new Map<string, (event: { payload: unknown }) => void>(),
);
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name, listener) => {
    events.set(name, listener);
    return () => events.delete(name);
  }),
}));
function result(text?: string, notice?: string, id = dictation.owner?.id) {
  events.get("dictation-result")?.({ payload: { id, text, notice } });
}
function draft(): DictationDraft {
  return {
    draft: "Bring a book tomorrow.",
    draftSelection: { start: 6, end: 12, direction: "forward" },
    dictationNotice: null,
    dictationInserted: 0,
    unsaved: false,
  };
}
beforeEach(async () => {
  vi.clearAllMocks();
  Object.assign(dictation, {
    supported: true,
    model: "ready",
    mobileDownload: false,
    progress: 100,
    busy: false,
    owner: null,
  });
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === "dictation_snapshot") return { ...dictation };
    if (command === "dictation_control") result();
  });
  await initializeDictation();
});
afterEach(() => {
  stopDictationListeners();
  events.clear();
});

test("dictation sounds follow confirmed capture transitions once, not permission or transcription results", async () => {
  await startDictation("scope", "chat", vi.fn());
  expect(setRecording).toHaveBeenLastCalledWith(true);
  expect(dictationSound).not.toHaveBeenCalled();
  dictation.owner = { ...dictation.owner!, phase: "recording" };
  await refreshDictation();
  await refreshDictation();
  expect(dictationSound).toHaveBeenCalledExactlyOnceWith("start");
  dictation.owner = { ...dictation.owner, phase: "transcribing" };
  await refreshDictation();
  expect(setRecording).toHaveBeenLastCalledWith(false);
  result("hello");
  expect(vi.mocked(dictationSound).mock.calls).toEqual([["start"], ["stop"]]);
});

test("an interruption sounds once for the owning recording, never as a normal stop", async () => {
  await startDictation("scope", "chat", vi.fn());
  const id = dictation.owner!.id;
  result(undefined, "interrupted", "unrelated");
  result(undefined, "interrupted", id);
  result(undefined, "interrupted", id);
  expect(dictationSound).toHaveBeenCalledExactlyOnceWith("interrupted");
});

test("offers the mobile-data override only when the download is waiting for it", async () => {
  const settings = mount(DictationSettings);
  try {
    dictation.model = "waiting";
    await flushPromises();
    expect(settings.get('[role="status"]').text()).toContain(
      "⟦dictation.waitingDetail⟧",
    );
    expect(settings.find("button").exists()).toBe(false);
    expect(invoke).not.toHaveBeenCalledWith(
      "dictation_control",
      expect.anything(),
    );

    dictation.mobileDownload = true;
    await flushPromises();
    expect(settings.get('[role="status"]').text()).toContain(
      "⟦dictation.waitingMobile⟧",
    );
    const download = settings.get("button");
    expect(download.text()).toBe("⟦dictation.downloadMobile⟧");
    await download.trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("dictation_control", {
      action: "download",
    });

    dictation.model = "failed";
    await flushPromises();
    const retry = settings.get("button");
    expect(retry.text()).toBe("⟦dictation.retry⟧");
    await retry.trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenLastCalledWith("dictation_control", {
      action: "retry",
    });
  } finally {
    settings.unmount();
  }
});

test("microphone levels belong only to the active recording and never refresh snapshots", async () => {
  await startDictation("garden", "first", vi.fn());
  const owner = dictation.owner!;
  const level = (id: string, value: number) =>
    events.get("dictation-level")?.({ payload: { id, level: value } });
  level(owner.id, 0.8);
  expect(dictationLevel.value).toBe(0);
  dictation.owner = { ...owner, phase: "recording" };
  vi.mocked(invoke).mockClear();
  level(owner.id, 0.8);
  expect(dictationLevel.value).toBe(0.8);
  level("stale", 0.1);
  level(owner.id, NaN);
  expect(dictationLevel.value).toBe(0.8);
  level(owner.id, 2);
  expect(dictationLevel.value).toBe(1);
  expect(invoke).not.toHaveBeenCalled();
  dictation.owner = { ...owner, phase: "transcribing" };
  await refreshDictation();
  expect(dictationLevel.value).toBe(0);
  level(owner.id, 0.9);
  expect(dictationLevel.value).toBe(0);
});

test("recording completion and listener teardown clear microphone feedback", async () => {
  await startDictation("garden", "first", vi.fn());
  dictation.owner = { ...dictation.owner!, phase: "recording" };
  events.get("dictation-level")?.({
    payload: { id: dictation.owner.id, level: 0.7 },
  });
  result();
  expect(dictationLevel.value).toBe(0);
  dictationLevel.value = 0.5;
  stopDictationListeners();
  expect(dictationLevel.value).toBe(0);
  expect(events.has("dictation-level")).toBe(false);
});

test("unavailable native dictation does not fail application initialization or lock typed input", async () => {
  stopDictationListeners();
  vi.mocked(invoke).mockRejectedValue(new Error("unavailable"));
  await expect(initializeDictation()).resolves.toBeUndefined();
  expect(dictation).toMatchObject({
    model: "failed",
    busy: false,
    owner: null,
  });
});

test("reserves admission before permission and rejects competing starts", async () => {
  const complete = vi.fn();
  await Promise.all([
    startDictation("garden", "first", complete),
    startDictation("reading", "second", complete),
  ]);
  expect(
    vi.mocked(invoke).mock.calls.filter(([name]) => name === "dictation_start"),
  ).toHaveLength(1);
  expect(dictation.owner).toMatchObject({
    scope: "garden",
    conversation: "first",
    phase: "permission",
  });
});

test("inserts once into the originating draft's latest text and selection, and persists it", async () => {
  const first = draft(),
    other = draft();
  const save = vi.fn(async () => {});
  await dictateDraft("garden", "first", first, () => true, save);
  const id = dictation.owner!.id;
  first.draft = "Before: replace this. After.";
  first.draftSelection = { start: 8, end: 20, direction: "backward" };
  result("a notebook");
  expect(first.draft).toBe("Before: a notebook. After.");
  expect(first.draftSelection).toEqual({
    start: 18,
    end: 18,
    direction: "none",
  });
  expect(other.draft).toBe("Bring a book tomorrow.");
  expect(save).toHaveBeenCalledTimes(1);
  result("duplicate", undefined, id);
  expect(first.draft).toBe("Before: a notebook. After.");
  expect(save).toHaveBeenCalledTimes(1);
});

for (const notice of ["failed", "denied", "interrupted"] as const) {
  test(`${notice} preserves edits and selection without saving`, async () => {
    const state = draft(),
      save = vi.fn(async () => {});
    await dictateDraft("garden", "first", state, () => true, save);
    state.draft = "Keep my edit";
    state.draftSelection = { start: 1, end: 5, direction: "forward" };
    result(undefined, notice);
    expect(state).toMatchObject({
      draft: "Keep my edit",
      draftSelection: { start: 1, end: 5 },
      dictationNotice: notice,
    });
    expect(save).not.toHaveBeenCalled();
    expect(dictation.busy).toBe(false);
  });
}

for (const notice of [undefined, "noSpeech"] as const) {
  test(`empty dictation with ${notice} finishes silently without changing the draft`, async () => {
    const state = draft();
    const save = vi.fn(async () => {});
    await dictateDraft("garden", "first", state, () => true, save);
    const before = { ...state };
    result("", notice);
    expect(state).toEqual(before);
    expect(save).not.toHaveBeenCalled();
    expect(dictation.owner).toBeNull();
    expect(dictation.busy).toBe(false);
  });
}

test("a disposed workspace cannot receive a late transcript", async () => {
  const state = draft(),
    save = vi.fn(async () => {});
  let live = true;
  await dictateDraft("garden", "first", state, () => live, save);
  live = false;
  result("late result");
  expect(state.draft).toBe("Bring a book tomorrow.");
  expect(save).not.toHaveBeenCalled();
});

test("cancelling closure keeps recording and confirming discards before closure", async () => {
  await startDictation("garden", "first", vi.fn());
  dictation.owner = { ...dictation.owner!, phase: "recording" };
  const stay = confirmDiscardDictation("garden");
  confirmation.value!.decide(false);
  expect(await stay).toBe(false);
  expect(dictation.busy).toBe(true);
  const leave = confirmDiscardDictation("garden");
  confirmation.value!.decide(true);
  expect(await leave).toBe(true);
  expect(dictation.busy).toBe(false);
  expect(invoke).toHaveBeenCalledWith("dictation_control", {
    action: "discard",
    id: expect.any(String),
  });
});

test("closing the owning workspace asks during transcription and completion does not auto-close", async () => {
  await startDictation("garden", "first", vi.fn());
  dictation.owner = { ...dictation.owner!, phase: "transcribing" };
  expect(await confirmDiscardDictation("other")).toBe(true);
  expect(confirmation.value).toBeNull();
  const close = confirmDiscardDictation("garden");
  result("finished");
  expect(confirmation.value).not.toBeNull();
  confirmation.value!.decide(false);
  expect(await close).toBe(false);
  expect(
    vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === "dictation_control"),
  ).toHaveLength(0);
});
