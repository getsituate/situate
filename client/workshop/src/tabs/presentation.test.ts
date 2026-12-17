import { describe, expect, it } from "vitest";
import { activeTab, createTabsState } from "./model";
import { panePresentation } from "./presentation";
import {
  contentEnvelope,
  targetSize,
  type PlatformState,
} from "../workshop/platform/model";
import {
  foldRegion,
  type Pose,
  type Placement,
} from "../workshop/platform/duo";

function space(
  pose: Pose,
  keyboardOpen = false,
  placement: Placement = "full",
) {
  const env: PlatformState = {
    profile: "duo",
    pose,
    placement,
    keyboardOpen,
    showPlaceholders: true,
  };
  const content = contentEnvelope(env);
  return { ...content, fold: foldRegion(env, targetSize(env), content) };
}
describe("workspace pane presentation", () => {
  const pair = activeTab(createTabsState("tabs-tasks-chat"))!.layout;
  const three = activeTab(createTabsState("tabs-overview"))!.layout;
  it("uses the available space, including keyboard and Split View", () => {
    for (const pose of ["closed", "sideways", "tent"] as const)
      expect(panePresentation(pair, space(pose)).narrow).toBe(true);
    for (const placement of ["left", "right"] as const)
      expect(
        panePresentation(pair, space("book", false, placement)).narrow,
      ).toBe(true);
    expect(panePresentation(pair, space("open", true))).toEqual({
      narrow: false,
    });
    expect(panePresentation(three, space("open", true)).narrow).toBe(true);
    expect(panePresentation(three, space("portrait")).narrow).toBe(false);
  });
  it("reserves the actual bend only when it divides the two tracks", () => {
    expect(panePresentation(three, space("book")).divider).toEqual({
      first: 437.5,
      gap: 40,
    });
    expect(panePresentation(three, space("open")).divider).toBeUndefined();
    if (pair.kind !== "split") throw new Error("Missing split");
    const stacked = { ...pair, axis: "column" as const };
    expect(panePresentation(stacked, space("seated")).divider).toEqual({
      first: 305.5,
      gap: 40,
    });
    expect(panePresentation(stacked, space("seated", true)).narrow).toBe(true);
  });
});
