import { describe, expect, it } from "vitest";
import { createSimulation, reduceSimulation } from "../workshop/simulation";
import { currentScreen } from "../workshop/screen-controls";
import { scenarioForState } from "../workshop/scenario-catalog";
import { applyTrip, createTrip, tripIds, type TripAction } from "./model";

describe("Hamburg trip", () => {
  it.each(tripIds)(
    "preserves the active side of %s through folding and resets only on request",
    (id) => {
      const state = createSimulation(id, true);
      expect(currentScreen(state)).toBe("duo-trip");
      expect(scenarioForState(id).states.map((item) => item.id)).toEqual(
        tripIds,
      );
      const duo = reduceSimulation(state, {
        type: "environment",
        state: {
          profile: "duo",
          pose: "book",
          placement: "full",
          keyboardOpen: false,
          showPlaceholders: true,
        },
      });
      const focused = reduceSimulation(duo, {
        type: "trip",
        action: { type: "focus", side: "second" },
      });
      const closed = reduceSimulation(focused, {
        type: "duo",
        action: "closed",
      });
      expect(closed.trip?.active).toBe("second");
      expect(reduceSimulation(closed, { type: "reset" }).trip).toEqual(
        state.trip,
      );
    },
  );

  it("keeps independent edits when work stops, finishes and reverses", () => {
    const trip = createTrip("duo-work")!;
    const act = (type: "start" | "advance" | "stop" | "undo-step") =>
      applyTrip(trip, { type });
    act("start");
    act("stop");
    act("advance");
    expect(trip).toMatchObject({ work: "stopped", completed: 0 });
    act("start");
    act("advance");
    act("stop");
    act("advance");
    expect(trip.completed).toBe(1);
    applyTrip(trip, { type: "note", text: "Tickets" });
    act("start");
    act("advance");
    act("advance");
    act("advance");
    expect(trip).toMatchObject({ completed: 3, work: "done" });
    act("undo-step");
    expect(trip).toMatchObject({ completed: 2, note: "Tickets" });
  });

  it("never changes an event just by dictating or cancelling", () => {
    const trip = createTrip("duo-table")!;
    const apply = (...actions: TripAction[]) =>
      actions.forEach((action) => applyTrip(trip, action));
    apply({ type: "listen" }, { type: "review" }, { type: "cancel" });
    expect(trip.call).toBe("13:15");
    apply(
      { type: "manual" },
      { type: "time", value: "15:30" },
      { type: "move" },
    );
    expect(trip.call).toBe("15:30");
    apply({ type: "undo-move" });
    expect(trip.call).toBe("13:15");
  });

  it("builds a brief only from unique selected sources", () => {
    const trip = createTrip("duo-collect")!;
    applyTrip(trip, { type: "make" });
    expect(trip.checklist).toBe(false);
    for (const source of ["train", "hotel", "train"] as const)
      applyTrip(trip, { type: "add", source });
    applyTrip(trip, { type: "remove", source: "hotel" });
    applyTrip(trip, { type: "make" });
    expect(trip).toMatchObject({ selected: ["train"], checklist: true });
  });
});
