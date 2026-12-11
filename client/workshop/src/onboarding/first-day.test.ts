import { describe, expect, it } from "vitest";
import { activeTab, conversationId } from "../tabs/model";
import {
  createSimulation,
  reduceSimulation,
  type Simulation,
} from "../workshop/simulation";
import copy from "../localization/en.first-steps.json";
import {
  availableFirstSteps,
  workingMethodFile,
  type FirstDayAction,
} from "./first-day";

function opened() {
  return reduceSimulation(createSimulation("first-day-context"), {
    type: "first-day",
    action: { type: "open" },
  });
}
function entered() {
  return reduceSimulation(opened(), {
    type: "first-day",
    action: { type: "finale-finish" },
  });
}
function activeConversation(state: Simulation) {
  const tab = activeTab(state.tabs)!;
  return state.tabs.conversations[conversationId(tab.panes[tab.active]!)]!;
}

describe("first steps", () => {
  it("opens a workspace with an empty brief and plays its celebration only once", () => {
    const opening = opened();
    expect(opening.firstDay).toMatchObject({
      brief: "",
      finale: { status: "playing", run: 1 },
    });
    expect(opening.feature).toBe("tabs");
    const done = reduceSimulation(opening, {
      type: "first-day",
      action: { type: "finale-finish" },
    });
    expect(done.firstDay?.finale.status).toBe("done");
    const second = reduceSimulation(done, {
      type: "first-day",
      action: { type: "open" },
    });
    expect(second.firstDay?.finale).toEqual(done.firstDay?.finale);
  });
  it("opens a distinct conversation with an unsent prompt and keeps the previous draft", () => {
    const initial = entered();
    const before = activeConversation(initial);
    const typed = reduceSimulation(initial, {
      type: "tabs",
      action: { type: "draft", id: before.id, value: "A question of my own" },
    });
    const command = {
      type: "first-day",
      action: {
        type: "start-suggestion",
        suggestion: "email",
        pane: activeTab(typed.tabs)!.active,
      },
    } as const;
    const started = reduceSimulation(typed, command);
    expect(activeConversation(started)).toMatchObject({
      title: copy.items.email.label,
      draft: copy.items.email.prompt,
      messages: [],
    });
    expect(started.tabs.conversations[before.id]?.draft).toBe(
      "A question of my own",
    );
    expect(availableFirstSteps(started.firstDay!)).not.toContain("email");
    expect(reduceSimulation(started, command).tabs.conversations).toEqual(
      started.tabs.conversations,
    );
  });

  it("creates a working method draft without sending, saving rules, or replacing another draft", () => {
    const initial = createSimulation("first-day-working-method");
    const id = activeConversation(initial).id;
    let state = reduceSimulation(initial, {
      type: "tabs",
      action: { type: "draft", id, value: "A question of my own" },
    });
    function guide(action: FirstDayAction) {
      state = reduceSimulation(state, { type: "first-day", action });
    }
    guide({ type: "teach-method" });
    expect(state.firstDay?.workingMethod).toBe("intro");
    guide({ type: "find-method" });
    expect(state.feature).toBe("tabs");
    expect(state.firstDay?.workingMethod).toBe("intro");
    guide({ type: "show-method-files" });
    guide({ type: "find-method" });
    expect(state.editor.files).toEqual([]);
    guide({ type: "draft-method" });
    expect(activeConversation(state).id).toBe(id);
    const file = workingMethodFile();
    state = reduceSimulation(state, {
      type: "editor",
      state: { ...state.editor, files: [file], currentKey: file.key },
    });
    expect(state.firstDay?.workingMethod).toBe("document");
    guide({ type: "draft-method" });
    expect(activeConversation(state)).toMatchObject({
      draft: copy.workingMethod.prompt,
      messages: [],
    });
    expect(state.firstDay?.workingMethod).toBeNull();
    expect(state.editor.files).toEqual([file]);
    expect(state.tabs.conversations[id]?.draft).toBe("A question of my own");
  });

  it("does not offer or start a suggestion after dismissal", () => {
    const initial = entered();
    const pane = activeTab(initial.tabs)!.active;
    const dismissed = reduceSimulation(initial, {
      type: "first-day",
      action: { type: "show-suggestions", visible: false, pane },
    });
    expect(availableFirstSteps(dismissed.firstDay!)).toEqual([]);
    const started = reduceSimulation(dismissed, {
      type: "first-day",
      action: { type: "start-suggestion", suggestion: "notes", pane },
    });
    expect(started.tabs.conversations).toEqual(initial.tabs.conversations);
  });
});
