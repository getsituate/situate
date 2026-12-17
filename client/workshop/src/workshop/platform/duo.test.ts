import { describe, expect, it } from "vitest";
import {
  changeDuo,
  duoFromQuery,
  duoShortcut,
  foldRegion,
  type DuoAction,
} from "./duo";
import { contentEnvelope, createPlatformState, targetSize } from "./model";

function device(...actions: DuoAction[]) {
  return actions.reduce(changeDuo, createPlatformState("duo"));
}

describe("iPhone Duo", () => {
  it.each<[DuoAction, number, number, number, number, number]>([
    ["closed", 466, 678, 0, 0, 84],
    ["open", 951, 669, 0, 0, 84],
    ["portrait", 669, 951, 82, 0, 0],
    ["book", 951, 669, 0, 0, 84],
    ["seated", 669, 951, 82, 0, 0],
    ["tent", 678, 466, 0, 84, 0],
    ["sideways", 678, 466, 0, 84, 0],
  ])(
    "%s uses distinct display and content bounds",
    (pose, width, height, top, left, right) => {
      const state = device(pose);
      expect(targetSize(state)).toEqual({ width, height });
      expect(contentEnvelope(state)).toEqual({
        width: width - left - right,
        height: height - top - 34,
        top,
        left,
        right,
        bottom: 34,
        keyboard: 0,
      });
    },
  );

  it("only captures available preview shortcuts outside composition", () => {
    const event = (init: KeyboardEventInit = {}) =>
      new KeyboardEvent("keydown", {
        cancelable: true,
        code: "Digit2",
        ctrlKey: true,
        shiftKey: true,
        ...init,
      });
    for (const input of [
      event({ isComposing: true }),
      event({ altKey: true }),
      event({ ctrlKey: false }),
      event({ code: "Digit8" }),
    ]) {
      expect(duoShortcut(input, device())).toBeUndefined();
      expect(input.defaultPrevented).toBe(false);
    }
    const input = event();
    expect(duoShortcut(input, createPlatformState("ios"))).toBeUndefined();
    expect(input.defaultPrevented).toBe(false);
    expect(duoShortcut(input, device())).toBe("open");
    expect(input.defaultPrevented).toBe(true);
  });

  it("rotates each display and leaves split view when it no longer fits", () => {
    expect(device("rotate")).toEqual(device("sideways"));
    expect(device("open", "rotate")).toEqual(device("portrait"));
    expect(device("open", "left", "book", "rotate")).toEqual(device("seated"));
    expect(device("open", "right", "closed", "open")).toEqual(device("open"));
    expect(device("closed", "right")).toEqual(device("closed"));
    expect(duoFromQuery(new URLSearchParams("pose=book&split=left"))).toEqual({
      pose: "book",
      placement: "left",
    });
    for (const pose of ["seated", "unknown"]) {
      expect(
        duoFromQuery(new URLSearchParams(`pose=${pose}&split=right`)),
      ).toEqual({
        pose: pose === "seated" ? pose : "closed",
        placement: "full",
      });
    }
  });

  it("keeps the physical fold independent of keyboard and asymmetric insets", () => {
    const fold = (...actions: DuoAction[]) => {
      const state = { ...device(...actions), keyboardOpen: true };
      return foldRegion(state, targetSize(state), contentEnvelope(state));
    };
    expect(fold("open")).toBeUndefined();
    expect(fold("book")).toEqual({
      left: 455.5,
      top: 0,
      width: 40,
      height: 375,
    });
    expect(fold("seated")).toEqual({
      left: 0,
      top: 373.5,
      width: 669,
      height: 40,
    });
    expect(fold("book", "left")).toMatchObject({ left: 371.5, width: 13.5 });
    expect(fold("book", "right")).toMatchObject({ left: 0, width: 13.5 });
  });

  it("uses measured bounds when the window manager constrains the preview", () => {
    const state = device("book");
    const size = { width: 600, height: 400 };
    const content = contentEnvelope(state, size);
    expect(foldRegion(state, size, content)?.left).toBe(280);
    expect(contentEnvelope(state, { width: 40, height: 5 })).toMatchObject({
      width: 0,
      height: 0,
      right: 40,
    });
  });
});
