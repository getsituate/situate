import { mount } from "@vue/test-utils";
import { afterEach, expect, it, vi } from "vitest";
import WorkspaceActionStatus from "./WorkspaceActionStatus.vue";

afterEach(() => {
  vi.useRealTimers();
});

it("only shows the overlay for actions still pending after 200 ms", async () => {
  vi.useFakeTimers();
  const fast = mount(WorkspaceActionStatus, { props: { action: "open" } });
  await vi.advanceTimersByTimeAsync(199);
  expect(fast.find("[data-visible]").exists()).toBe(false);
  expect(fast.text()).toBe("");
  fast.unmount();
  expect(vi.getTimerCount()).toBe(0);

  const slow = mount(WorkspaceActionStatus, { props: { action: "close" } });
  await vi.advanceTimersByTimeAsync(200);
  expect(slow.get("[data-visible] [role=status]").text()).toBe(
    "Closing workspace…",
  );
  slow.unmount();
});
