import { effectScope, nextTick, ref } from "vue";
import { expect, test, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { useCatalogRefresh } from "./useCatalogRefresh";
import { getStatus } from "./api";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(null),
}));

test("catalog checks follow the visible connection, not status reads or object replacements", async () => {
  vi.useFakeTimers();
  const view = effectScope();
  const scope = ref<string>();
  const config = ref({ connectionId: "work" });
  const checks = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === "ai_check_model_catalog")
      .map(([, args]) => args);
  try {
    view.run(() =>
      useCatalogRefresh(
        () => scope.value,
        () => config.value.connectionId,
      ),
    );
    expect(checks()).toEqual([]);
    scope.value = "garden";
    await nextTick();
    await getStatus("garden");
    config.value = { connectionId: "work" };
    await nextTick();
    expect(checks()).toEqual([{ scope: "garden", connectionId: "work" }]);
    config.value = { connectionId: "other" };
    await nextTick();
    vi.advanceTimersByTime(3_600_000);
    expect(checks().slice(1)).toEqual([
      { scope: "garden", connectionId: "other" },
      { scope: "garden", connectionId: "other" },
    ]);
    scope.value = undefined;
    await nextTick();
    vi.advanceTimersByTime(3_600_000);
    expect(checks()).toHaveLength(3);
  } finally {
    view.stop();
    vi.useRealTimers();
  }
});
