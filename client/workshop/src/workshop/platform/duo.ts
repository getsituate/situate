import type { PlatformState, ViewSize } from "./model";

export const poseButtons = [
  "closed",
  "open",
  "portrait",
  "book",
  "seated",
  "tent",
] as const;
const poses = [...poseButtons, "sideways"] as const;
export type Pose = (typeof poses)[number];
export const placements = ["full", "left", "right"] as const;
export type Placement = (typeof placements)[number];
export type DuoAction = Pose | Placement | "rotate";

const rotated: Record<Pose, Pose> = {
  closed: "sideways",
  sideways: "closed",
  tent: "closed",
  open: "portrait",
  portrait: "open",
  book: "seated",
  seated: "book",
};

export function supportsSplit(pose: Pose) {
  return pose === "open" || pose === "book";
}

export const shortcuts: readonly DuoAction[] = [
  "full",
  ...poseButtons,
  "rotate",
  "left",
  "right",
];

export function duoShortcut(event: KeyboardEvent, state: PlatformState) {
  if (
    state.profile !== "duo" ||
    !event.ctrlKey ||
    !event.shiftKey ||
    event.metaKey ||
    event.altKey ||
    event.isComposing ||
    event.defaultPrevented ||
    !/^Digit[0-9]$/.test(event.code)
  )
    return;
  const action = shortcuts[Number(event.code.at(-1))];
  if (
    !action ||
    (placements.some((p) => p === action) && !supportsSplit(state.pose))
  )
    return;
  event.preventDefault();
  event.stopPropagation();
  return event.repeat ? undefined : action;
}

export function duoFromQuery(query: URLSearchParams): {
  pose: Pose;
  placement: Placement;
} {
  const pose = poses.find((p) => p === query.get("pose")) ?? "closed";
  const placement = placements.find((p) => p === query.get("split"));
  return {
    pose,
    placement: supportsSplit(pose) ? (placement ?? "full") : "full",
  };
}

export function changeDuo(
  state: PlatformState,
  action: DuoAction,
): PlatformState {
  if (state.profile !== "duo") return state;
  if (action === "left" || action === "right" || action === "full") {
    return supportsSplit(state.pose) ? { ...state, placement: action } : state;
  }
  const pose = action === "rotate" ? rotated[state.pose] : action;
  return {
    ...state,
    pose,
    placement: supportsSplit(pose) ? state.placement : "full",
  };
}

const outer = { width: 466, height: 678 };
export function duoGeometry(pose: Pose, placement: Placement) {
  const split = placement !== "full";
  const sideways = pose === "sideways" || pose === "tent";
  const portrait = pose === "portrait" || pose === "seated";
  const size =
    pose === "closed"
      ? outer
      : sideways
        ? { width: outer.height, height: outer.width }
        : portrait
          ? { width: 669, height: 951 }
          : { width: split ? 469 : 951, height: 669 };
  const left = placement === "left" || sideways;
  return {
    ...size,
    top: portrait ? 82 : 0,
    bottom: 34,
    left: left ? 84 : 0,
    right: portrait || left ? 0 : 84,
  };
}

// The bend is centered on the display, not the inset content or the area above the keyboard.
export function foldRegion(
  state: PlatformState,
  size: ViewSize,
  content: ViewSize & { top: number; left: number },
) {
  if (
    state.profile !== "duo" ||
    (state.pose !== "book" && state.pose !== "seated")
  )
    return;
  const vertical = state.pose === "book";
  const { placement } = state;
  const length = vertical ? size.width : size.height;
  const offset = vertical ? content.left : content.top;
  const limit = vertical ? content.width : content.height;
  // The split divider takes 13 of the 40 points between the two windows.
  const start =
    placement === "full"
      ? length / 2 - 20
      : placement === "left"
        ? length - 13.5
        : 0;
  const end = start + (placement === "full" ? 40 : 13.5);
  const from = Math.max(0, start - offset);
  const to = Math.min(limit, end - offset);
  if (to <= from) return;
  return vertical
    ? { left: from, top: 0, width: to - from, height: content.height }
    : { left: 0, top: from, width: content.width, height: to - from };
}
