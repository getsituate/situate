import copy from "../localization/en.first-steps.json" with { type: "json" };
import {
  newFinale,
  type FinaleAction,
  type FinaleState,
} from "../workspaces/setup-journey/finale/score";

export type FirstStep = keyof typeof copy.items;
const firstSteps = Object.keys(copy.items) as FirstStep[];

export interface FirstDayState {
  stage: "overview" | "plugins" | "brief";
  brief: string;
  workspaceId: string | null;
  started: Partial<Record<FirstStep, string>>;
  hideFirstSteps: boolean;
  finale: FinaleState;
}

export type FirstDayAction =
  | { type: "continue" }
  | { type: "back" }
  | { type: "brief"; value: string }
  | { type: "open" }
  | { type: "start-suggestion"; suggestion: FirstStep; pane: string }
  | { type: "show-suggestions"; visible: boolean; pane?: string }
  | FinaleAction;

export function createFirstDay(): FirstDayState {
  return {
    stage: "overview",
    brief: "",
    workspaceId: null,
    started: {},
    hideFirstSteps: false,
    finale: newFinale(),
  };
}

export const availableFirstSteps = (state: FirstDayState) =>
  state.hideFirstSteps ? [] : firstSteps.filter((id) => !state.started[id]);
