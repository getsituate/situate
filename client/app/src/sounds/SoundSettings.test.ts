import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { nextTick } from "vue";
import { dictation } from "../dictation/runtime";
import { soundSettings } from "./runtime";
import SoundSettings from "./SoundSettings.vue";

enableAutoUnmount(afterEach);
beforeEach(() => {
  vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  dictation.supported = false;
  dictation.busy = false;
  localStorage.clear();
  soundSettings.enabled = soundSettings.reply = true;
});

test("a failed save restores the switch and allows a retry after dismissal", async () => {
  const view = mount(SoundSettings);
  const reply = view.get<HTMLInputElement>('input[id$="-sound-reply"]');
  vi.spyOn(Storage.prototype, "setItem").mockImplementationOnce(() => {
    throw new DOMException("Storage full", "QuotaExceededError");
  });
  await reply.setValue(false);
  expect(reply.element.checked).toBe(true);
  expect(view.get('dialog [role="alert"]').text()).toContain(
    "Couldn’t save this sound setting",
  );
  await view.get("dialog button").trigger("click");
  expect(view.find("dialog").exists()).toBe(false);
  await reply.setValue(false);
  expect(localStorage.getItem("situate.sounds.reply")).toBe("false");
  const master = view.get(".master input");
  await master.setValue(false);
  expect(reply.element.disabled).toBe(true);
  await master.setValue(true);
  expect(reply.element.disabled).toBe(false);
  expect(reply.element.checked).toBe(false);
});

test("dictation support controls recording cues and a busy microphone blocks previews", async () => {
  const view = mount(SoundSettings);
  const selector = 'button[aria-label="Play sound: Recording started"]';
  expect(view.find(selector).exists()).toBe(false);
  dictation.supported = true;
  dictation.busy = true;
  await nextTick();
  const preview = view.get<HTMLButtonElement>(selector);
  expect(preview.element.disabled).toBe(true);
  dictation.busy = false;
  await nextTick();
  expect(preview.element.disabled).toBe(false);
  vi.stubGlobal("AudioContext", undefined);
  await preview.trigger("click");
  await flushPromises();
  expect(view.get('dialog [role="alert"]').text()).toContain(
    "Couldn’t play the sound",
  );
});
