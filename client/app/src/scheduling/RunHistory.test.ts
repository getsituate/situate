import { flushPromises, mount } from "@vue/test-utils";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { SituateDisclosure } from "@situate/ui";
import RunHistory from "./RunHistory.vue";
import type { ScheduleRow, ScheduleRun } from "./model";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

function run(
  position: number,
  status: ScheduleRun["status"] = "completed",
): ScheduleRun {
  return {
    position,
    due: position * 1000,
    device: "local",
    status,
    conversation: null,
  };
}

it("shows new runs and terminal statuses without losing older entries or moving the cursor", async () => {
  const first = { incarnation: "installed", positions: { local: 3 } };
  const second = { incarnation: "installed", positions: { local: 1 } };
  const row: ScheduleRow = {
    id: "brief",
    plugin: "notes",
    title: "Morning brief",
    runVersion: "fixture-version",
    description: "",
    rule: { kind: "once", at: 1 },
    paused: false,
    unavailable: false,
    allowMultipleDevices: false,
    devices: ["local"],
    next: null,
    runs: [run(4, "running"), run(3)],
    olderRuns: first,
  };
  vi.mocked(invoke)
    .mockReset()
    .mockResolvedValueOnce({ runs: [run(2), run(1)], olderRuns: second })
    .mockResolvedValueOnce({ runs: [run(0)], olderRuns: null });
  const wrapper = mount(RunHistory, {
    props: {
      workspaceId: "garden",
      row,
      devices: [{ id: "local", name: "Studio Mac" }],
    },
  });
  try {
    wrapper.getComponent(SituateDisclosure).vm.$emit("update:open", true);
    await flushPromises();
    await wrapper.get("button").trigger("click");
    await flushPromises();
    expect(wrapper.findAll("li")).toHaveLength(4);

    await wrapper.setProps({
      row: {
        ...row,
        runs: [{ ...run(4, "running"), manual: true }, run(4, "failed")],
        olderRuns: { ...first, positions: { local: 4 } },
      },
    });
    expect(wrapper.findAll("li")[0]?.text()).toContain(
      "⟦scheduling.manualRun⟧",
    );
    const entries = wrapper.findAll("li strong").map((entry) => entry.text());
    expect(entries).toEqual([
      "⟦scheduling.running⟧",
      "⟦scheduling.failed⟧",
      "⟦scheduling.completed⟧",
      "⟦scheduling.completed⟧",
      "⟦scheduling.completed⟧",
    ]);
    await wrapper.get("button").trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenLastCalledWith("plugin_schedule_history", {
      scope: "garden",
      plugin: "notes",
      schedule: "brief",
      before: second,
    });
    expect(wrapper.findAll("li")).toHaveLength(6);
  } finally {
    wrapper.unmount();
  }
});

it("keeps readable results and their conversation link when an older page fails", async () => {
  const row: ScheduleRow = {
    id: "report",
    plugin: "notes",
    title: "Report",
    runVersion: "fixture-version",
    description: "",
    rule: { kind: "once", at: 1 },
    paused: false,
    unavailable: false,
    allowMultipleDevices: false,
    devices: ["local"],
    next: null,
    historyUnavailable: true,
    runs: [{ ...run(3), conversation: "report-chat" }],
    olderRuns: { incarnation: "installed", positions: { local: 3 } },
  };
  const failure = "native.scheduling.storageUnavailable";
  vi.mocked(invoke).mockReset().mockRejectedValueOnce(failure);
  const view = mount(RunHistory, {
    props: { workspaceId: "garden", row, devices: [] },
  });
  try {
    const toggle = view.getComponent(SituateDisclosure);
    toggle.vm.$emit("update:open", true);
    await flushPromises();
    expect(view.text()).toContain("⟦scheduling.historyUnavailable⟧");
    const buttons = view.findAll("button");
    await buttons
      .find((item) => item.text() === "⟦scheduling.openConversation⟧")!
      .trigger("click");
    expect(view.emitted("conversation")).toEqual([["report-chat"]]);
    await buttons
      .find((item) => item.text() === "⟦scheduling.loadOlder⟧")!
      .trigger("click");
    await flushPromises();
    expect(view.emitted("error")).toEqual([[failure]]);
    expect(view.findAll("li")).toHaveLength(1);
    toggle.vm.$emit("update:open", false);
    await view.setProps({
      row: { ...row, runs: [], olderRuns: null, historyUnavailable: false },
    });
    toggle.vm.$emit("update:open", true);
    await flushPromises();
    expect(view.text()).toContain("⟦scheduling.neverRun⟧");
  } finally {
    view.unmount();
  }
});
