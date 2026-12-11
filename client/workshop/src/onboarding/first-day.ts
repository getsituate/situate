import type { EditorFile } from "../editor/model";
import copy from "../localization/en.first-steps.json" with { type: "json" };
import {
  newFinale,
  type FinaleAction,
  type FinaleState,
} from "../workspaces/setup-journey/finale/score";

export type FirstStep = keyof typeof copy.items;
const firstSteps = Object.keys(copy.items) as FirstStep[];

export type WorkingMethodStep = "intro" | "files" | "find" | "document";
export const workingMethodName = "working-method.md";

export function workingMethodFile(content = ""): EditorFile {
  return {
    key: workingMethodName,
    name: workingMethodName,
    folder: "",
    content,
    draft: content,
    versions: [],
    deleted: false,
    saveError: false,
  };
}

export interface FirstDayState {
  stage: "overview" | "plugins" | "brief";
  brief: string;
  workspaceId: string | null;
  started: Partial<Record<FirstStep, string>>;
  hideFirstSteps: boolean;
  workingMethod: WorkingMethodStep | null;
  methodConversation: string | null;
  finale: FinaleState;
}

export type FirstDayAction =
  | { type: "continue" }
  | { type: "back" }
  | { type: "brief"; value: string }
  | { type: "open" }
  | { type: "start-suggestion"; suggestion: FirstStep; pane: string }
  | { type: "show-suggestions"; visible: boolean; pane?: string }
  | {
      type:
        | "teach-method"
        | "show-method-files"
        | "find-method"
        | "draft-method"
        | "close-method";
    }
  | FinaleAction;

export function createFirstDay(): FirstDayState {
  return {
    stage: "overview",
    brief: "",
    workspaceId: null,
    started: {},
    hideFirstSteps: false,
    workingMethod: null,
    methodConversation: null,
    finale: newFinale(),
  };
}

export const availableFirstSteps = (state: FirstDayState) =>
  state.hideFirstSteps ? [] : firstSteps.filter((id) => !state.started[id]);
