import copy from "../localization/en.duo-trip.json" with { type: "json" };

export { copy };
export const tripIds = [
  "duo-reference",
  "duo-work",
  "duo-table",
  "duo-desk",
  "duo-collect",
] as const;
export type TripId = (typeof tripIds)[number];
export const sources = ["train", "review", "hotel"] as const;
export type Source = (typeof sources)[number];
export const workSteps = ["train", "hotel", "review"] as const;
export const times = { train: "08:32", hotel: "11:15", review: "13:00" };
export const icons = {
  train: "notes",
  review: "calendar",
  hotel: "mail",
} as const;
export type Side = "first" | "second";
export interface Trip {
  id: TripId;
  active: Side;
  source: Source;
  answers: Source[];
  completed: number;
  work: "ready" | "running" | "stopped" | "done";
  note: string;
  checked: string[];
  call: string;
  previousCall: string | null;
  voice: "idle" | "listening" | "review" | "manual";
  proposedTime: string;
  selected: Source[];
  checklist: boolean;
}

export function createTrip(scenario: string): Trip | null {
  const id = tripIds.find((item) => item === scenario);
  if (!id) return null;
  return {
    id,
    active: "first",
    source: "hotel",
    answers: [],
    completed: 0,
    work: "ready",
    note: id === "duo-desk" ? copy.desk.body : "",
    checked: [],
    call: "13:15",
    previousCall: null,
    voice: "idle",
    proposedTime: "",
    selected: [],
    checklist: false,
  };
}

export type TripAction =
  | { type: "focus"; side: Side }
  | { type: "reference"; source: Source }
  | { type: "ask" }
  | { type: "start" | "stop" | "advance" | "undo-step" }
  | { type: "note"; text: string }
  | { type: "check"; key: string }
  | { type: "listen" | "review" | "manual" | "cancel" | "move" | "undo-move" }
  | { type: "time"; value: string }
  | { type: "add" | "remove"; source: Source }
  | { type: "make" | "edit" };

// The workshop reducer owns the copy. A resize never advances a task or starts dictation.
export function applyTrip(trip: Trip, action: TripAction) {
  switch (action.type) {
    case "focus":
      trip.active = action.side;
      break;
    case "reference":
      trip.source = action.source;
      trip.active = "second";
      break;
    case "ask":
      trip.answers = [
        ...trip.answers.filter((item) => item !== trip.source),
        trip.source,
      ];
      trip.active = "first";
      break;
    case "start":
      if (trip.completed < workSteps.length) trip.work = "running";
      break;
    case "stop":
      if (trip.work === "running") trip.work = "stopped";
      break;
    case "advance":
      if (trip.work !== "running") return;
      trip.completed++;
      if (trip.completed === workSteps.length) trip.work = "done";
      break;
    case "undo-step":
      if (trip.work !== "running" && trip.completed) {
        trip.completed--;
        trip.work = trip.completed ? "stopped" : "ready";
      }
      break;
    case "note":
      trip.note = action.text;
      break;
    case "check":
      trip.checked = trip.checked.includes(action.key)
        ? trip.checked.filter((item) => item !== action.key)
        : [...trip.checked, action.key];
      break;
    case "listen":
      trip.voice = "listening";
      break;
    case "review":
      trip.voice = "review";
      trip.proposedTime = "16:00";
      break;
    case "manual":
      trip.voice = "manual";
      trip.proposedTime = trip.call;
      break;
    case "cancel":
      trip.voice = "idle";
      break;
    case "time":
      trip.proposedTime = action.value;
      break;
    case "move":
      if (!trip.proposedTime || trip.proposedTime === trip.call) return;
      trip.previousCall = trip.call;
      trip.call = trip.proposedTime;
      trip.voice = "idle";
      trip.active = "first";
      break;
    case "undo-move":
      if (trip.previousCall) trip.call = trip.previousCall;
      trip.previousCall = null;
      break;
    case "add":
      if (!trip.selected.includes(action.source)) {
        trip.selected.push(action.source);
        trip.checklist = false;
      }
      break;
    case "remove":
      trip.selected = trip.selected.filter((item) => item !== action.source);
      trip.checked = trip.checked.filter((item) => item !== action.source);
      trip.checklist = false;
      break;
    case "make":
      trip.checklist = trip.selected.length > 0;
      break;
    case "edit":
      trip.checklist = false;
      break;
  }
}
