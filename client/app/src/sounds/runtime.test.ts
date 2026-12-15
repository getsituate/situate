import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { flushPromises } from "@vue/test-utils";
import {
  chatSound,
  dictationSound,
  listenForSounds,
  previewSound,
  setRecording,
  setSoundSetting,
  showChat,
  soundSettings,
} from "./runtime";

const start = vi.fn();
const stop = vi.fn();
let dispose: () => void;
beforeEach(() => {
  vi.stubGlobal(
    "AudioContext",
    class {
      state = "running";
      decodeAudioData = async () => ({});
      createBufferSource = () => ({ connect: vi.fn(), start, stop });
      close = async () => {};
    },
  );
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => ({
      ok: true,
      arrayBuffer: async () => new ArrayBuffer(4),
    })),
  );
  dispose = listenForSounds();
});
afterEach(() => {
  localStorage.clear();
  window.dispatchEvent(new StorageEvent("storage"));
  dispose();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

test("plays one sound for concurrent replies and preserves individual choices across master mute", async () => {
  expect(soundSettings.enabled).toBe(true);
  chatSound("reply", {});
  chatSound("reply", {});
  await flushPromises();
  expect(start).toHaveBeenCalledTimes(1);
  setSoundSetting("question", false);
  setSoundSetting("enabled", false);
  expect(stop).toHaveBeenCalledOnce();
  dictationSound("start");
  setSoundSetting("enabled", true);
  chatSound("question", {});
  await flushPromises();
  expect(start).toHaveBeenCalledTimes(1);
  expect(await previewSound("question")).toBe(true);
  expect(start).toHaveBeenCalledTimes(2);
});

test("a cached sound waits for a suspended audio device to resume", async () => {
  let resume!: () => void;
  let state = "running";
  vi.stubGlobal(
    "AudioContext",
    class {
      get state() {
        return state;
      }
      resume = () =>
        new Promise<void>((resolve) => {
          resume = () => {
            state = "running";
            resolve();
          };
        });
      decodeAudioData = async () => ({});
      createBufferSource = () => ({ connect: vi.fn(), start, stop });
      close = async () => {};
    },
  );
  expect(await previewSound("reply")).toBe(true);
  state = "suspended";
  const playing = previewSound("reply");
  await flushPromises();
  expect(start).toHaveBeenCalledOnce();
  resume();
  expect(await playing).toBe(true);
  expect(start).toHaveBeenCalledTimes(2);
});

test("a recording cancels pending audio and blocks chat sounds and previews", async () => {
  chatSound("reply", {});
  setRecording(true);
  chatSound("error", {});
  expect(await previewSound("plugin")).toBe(false);
  await flushPromises();
  expect(start).not.toHaveBeenCalled();
  dictationSound("start");
  await flushPromises();
  expect(start).toHaveBeenCalledOnce();
});

test("background mode considers every visible pane and window focus", async () => {
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const chat = {};
  const first = showChat(chat);
  const second = showChat(chat);
  setSoundSetting("backgroundOnly", true);
  first();
  chatSound("question", chat);
  await flushPromises();
  expect(start).not.toHaveBeenCalled();
  focus.mockReturnValue(false);
  chatSound("question", chat);
  await flushPromises();
  expect(start).toHaveBeenCalledOnce();
  focus.mockReturnValue(true);
  second();
  chatSound("question", chat);
  await flushPromises();
  expect(start).toHaveBeenCalledTimes(2);
});

test("other windows follow device preferences and an unavailable output does not block work", async () => {
  localStorage.setItem("situate.sounds.reply", "false");
  window.dispatchEvent(
    new StorageEvent("storage", { key: "situate.sounds.reply" }),
  );
  expect(soundSettings.reply).toBe(false);
  vi.stubGlobal("AudioContext", undefined);
  chatSound("plugin", {});
  expect(await previewSound("error")).toBe(false);
});
