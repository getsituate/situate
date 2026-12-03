import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, test, vi } from "vitest";
import { flushPromises } from "@vue/test-utils";
import { scheduleConversationPrefetch } from "./conversation-prefetch";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const native = vi.mocked(invoke);

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  native.mockReset();
});

test("closing the scope cancels preparation that has not reached idle time", () => {
  const request = vi.fn(() => 17);
  const cancel = vi.fn();
  vi.stubGlobal("requestIdleCallback", request);
  vi.stubGlobal("cancelIdleCallback", cancel);

  const stop = scheduleConversationPrefetch("workspace", ["first", "second"]);
  expect(request).toHaveBeenCalledOnce();
  expect(native).not.toHaveBeenCalled();
  stop();
  expect(cancel).toHaveBeenCalledExactlyOnceWith(17);
  expect(native).not.toHaveBeenCalled();
});

test("closing the scope cancels only the current chat and never starts the next", async () => {
  let start!: () => void;
  vi.stubGlobal("requestIdleCallback", (callback: () => void) => {
    start = callback;
    return 17;
  });
  vi.stubGlobal("cancelIdleCallback", vi.fn());
  let complete!: (keepGoing: boolean) => void;
  native.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        complete = resolve;
      }),
  );
  native.mockResolvedValueOnce(false);

  const stop = scheduleConversationPrefetch("workspace", ["first", "second"]);
  start();
  stop();
  complete(true);
  await flushPromises();
  expect(native.mock.calls).toEqual([
    ["ai_conversation_prefetch", { scope: "workspace", conversation: "first" }],
    [
      "ai_conversation_prefetch",
      { scope: "workspace", conversation: "first", cancel: true },
    ],
  ]);
});

test.each(["preempted", "unavailable"])(
  "does not prepare any further chats when the native read is %s",
  async (reason) => {
    vi.useFakeTimers();
    vi.stubGlobal("requestIdleCallback", undefined);
    native.mockResolvedValueOnce(true);
    if (reason === "preempted") native.mockResolvedValueOnce(false);
    else native.mockRejectedValueOnce("native.workspace.session.inactive");

    const stop = scheduleConversationPrefetch("workspace", [
      "first",
      "second",
      "third",
    ]);
    expect(native).not.toHaveBeenCalled();
    await vi.runAllTimersAsync();
    expect(native.mock.calls).toEqual([
      [
        "ai_conversation_prefetch",
        { scope: "workspace", conversation: "first" },
      ],
      [
        "ai_conversation_prefetch",
        { scope: "workspace", conversation: "second" },
      ],
    ]);
    stop();
  },
);
