import { mount } from "@vue/test-utils";
import { afterEach, expect, it, vi } from "vitest";
import { bytes, problem } from "../src/messages";
import { ApiError } from "../src/api";
import Report from "../src/ui/ReportDetail.vue";
import Account from "../src/ui/AccountDetail.vue";
import Login from "../src/SignIn.vue";
import { api } from "../src/api";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});
it("shows the retry delay when requests are throttled", () => {
  expect(problem(new ApiError(429, 23))).toBe(
    "Too many attempts. Try again later. (23 s)",
  );
});
it("includes staged bytes in the total only once", () => {
  const wrapper = mount(Account, {
    props: {
      account: {
        email: "demo@example.invalid",
        id: "a",
        sessions: 2,
        devices: 3,
        activeCopies: 1,
        usedBytes: 1536,
        stagedBytes: 512,
        limitBytes: 2048,
      },
    },
  });
  expect(wrapper.get("meter").element.value).toBe(1536);
  expect(wrapper.text()).toContain("1.5 KiB");
  expect(wrapper.text()).toContain("512 B");
  expect(bytes(0)).toBe("0 B");
  wrapper.unmount();
});
it("handles missing descriptions, zero counters and nested events", () => {
  const event = {
    event: "ui.open",
    level: "info",
    category: "navigation",
    occurredAt: 0,
    durationMs: 0,
  };
  const wrapper = mount(Report, {
    props: {
      report: {
        id: "r",
        receivedAt: 0,
        description: "",
        details: {
          platform: "test",
          architecture: "x64",
          appVersion: "1",
          platformVersion: "2",
          incidents: [
            {
              occurredAt: 0,
              code: "retry",
              count: 3,
              source: "ui",
              appVersion: "1",
              events: [event],
            },
          ],
          events: [],
        },
      },
    },
  });
  expect(wrapper.text()).toContain("No description provided.");
  expect(wrapper.get("details details").text()).toContain("ui.open");
  expect(wrapper.get("details details").text()).toContain("Duration (ms)0");
  wrapper.unmount();
});
it("verifies once with both challenges after resend and preserves leading zeroes", async () => {
  vi.useFakeTimers();
  vi.spyOn(api, "code")
    .mockResolvedValueOnce({ challengeId: "first" })
    .mockResolvedValueOnce({ challengeId: "second" });
  const verify = vi.spyOn(api, "verify").mockResolvedValue({ expiresIn: 60 });
  const wrapper = mount(Login, { props: { expired: false } });
  await wrapper.get("input").setValue("admin@example.invalid");
  await wrapper.get("form").trigger("submit");
  await vi.advanceTimersByTimeAsync(0);
  expect(wrapper.get(".actions button").attributes("disabled")).toBeDefined();
  await vi.advanceTimersByTimeAsync(60000);
  await wrapper.get(".actions button").trigger("click");
  await vi.advanceTimersByTimeAsync(0);
  await wrapper.get("input").setValue("001234");
  await wrapper.get("form").trigger("submit");
  expect(verify.mock.calls).toEqual([["second", "001234", "first"]]);
  wrapper.unmount();
});
