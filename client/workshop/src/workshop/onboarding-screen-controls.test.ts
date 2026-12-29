import { describe, expect, it } from "vitest";
import { currentScreen, screenControls } from "./screen-controls";
import { scenarioForState } from "./scenario-catalog";
import { scenarios, createSimulation, reduceSimulation } from "./simulation";

describe("screen controls", () => {
  it("registers the onboarding starting states in order", () => {
    const entries = scenarios.filter(
      (scenario) => scenario.group === "Onboarding",
    );
    expect(entries.map(({ id }) => id)).toEqual([
      "first-entry",
      "first-entry-create",
      "first-entry-ai",
      "first-entry-model",
      "first-day-explanation",
      "first-day-plugins",
      "first-day-context",
      "first-day-working-method",
      "first-day-working-method-existing",
    ]);
  });
  it("preserves direct links to AI setup and the two steps that follow it", () => {
    expect(scenarioForState("first-day-example").id).toBe("first-entry-ai");
    expect(scenarioForState("first-entry-paused").id).toBe("first-entry-ai");
    expect(
      scenarioForState("first-day-explanation").states.map(({ id }) => id),
    ).toEqual(["first-day-explanation", "first-day-plugins"]);
    expect(currentScreen(createSimulation("first-day-example"))).toBe("ai");
    expect(currentScreen(createSimulation("first-day-explanation"))).toBe(
      "first-day",
    );
    const plugins = createSimulation("first-day-plugins");
    expect(plugins.firstDay?.stage).toBe("plugins");
    expect(screenControls(plugins).label).toBe("Build with plugins");
  });

  it("follows navigation rather than the original scenario", () => {
    const initial = createSimulation("workspaces");
    const creation = reduceSimulation(initial, {
      type: "creating",
      value: true,
    });
    expect(creation.scenario).toBe("workspaces");
    expect(creation.firstEntry.step).toBe("intro");
    expect(screenControls(creation).controls).toEqual(["first-entry"]);
    const opened = reduceSimulation(creation, {
      type: "action",
      operation: { request: "create", action: "create", name: "Reading room" },
    });
    expect(opened.scenario).toBe("workspaces");
    expect(currentScreen(opened)).toBe("ai");
    expect(screenControls(opened).controls).toEqual(["ai", "first-entry"]);
    expect(opened.firstEntry.step).toBe("ai");
  });

  it("shows completion controls only while an action is pending", () => {
    const initial = createSimulation("workspaces");
    expect(screenControls(initial)).toMatchObject({
      canSetOutcome: true,
      canComplete: false,
    });
    const waiting = reduceSimulation(
      reduceSimulation(initial, { type: "outcome", outcome: "wait" }),
      {
        type: "action",
        operation: { request: "open", action: "pick" },
      },
    );
    expect(screenControls(waiting)).toMatchObject({
      canSetOutcome: false,
      canComplete: true,
    });
    const failed = reduceSimulation(waiting, { type: "finish", ok: false });
    expect(screenControls(failed)).toMatchObject({
      canSetOutcome: true,
      canComplete: false,
    });
    const reset = reduceSimulation(waiting, { type: "reset" });
    expect(screenControls(reset).canComplete).toBe(false);
  });
});
