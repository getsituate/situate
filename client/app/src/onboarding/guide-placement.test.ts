import { describe, expect, it } from "vitest";
import { placeGuide, spotlight } from "./guide-placement";

const desktop = { left: 0, top: 0, right: 1280, bottom: 800 };
const compact = { left: 12, top: 24, right: 348, bottom: 408 };
const panel = { width: 336, height: 170 };

describe("guide placement", () => {
  it("keeps the spotlight within the visible area", () => {
    expect(
      spotlight(compact, { left: 5, top: 25, right: 300, bottom: 80 }),
    ).toEqual({
      left: 12,
      top: 24,
      right: 304,
      bottom: 84,
    });
  });
  it("uses the requested spotlight padding without exceeding the visible area", () => {
    const anchor = { left: 20, top: 60, right: 336, bottom: 380 };
    expect(spotlight(compact, anchor, 12)).toEqual({
      left: 12,
      top: 48,
      right: 348,
      bottom: 392,
    });
  });
  it("aligns the panel beside a sidebar control when there is room", () => {
    expect(
      placeGuide(
        desktop,
        { left: 12, top: 118, right: 260, bottom: 162 },
        panel,
        false,
      ),
    ).toMatchObject({
      x: 274,
      y: 118,
    });
  });
  it("places the panel above a low control in a narrow viewport", () => {
    expect(
      placeGuide(
        compact,
        { left: 20, top: 280, right: 340, bottom: 330 },
        panel,
        false,
      ),
    ).toMatchObject({
      x: 24,
      y: 96,
    });
  });
  it("limits the panel height instead of covering the active control", () => {
    expect(
      placeGuide(
        compact,
        { left: 20, top: 170, right: 340, bottom: 266 },
        panel,
        false,
      ),
    ).toMatchObject({
      x: 24,
      y: 36,
      maxHeight: 120,
    });
  });
  it("keeps the reading panel and its action in the viewport when the document fills it", () => {
    expect(placeGuide(compact, compact, panel, true)).toMatchObject({
      x: 24,
      y: 226,
    });
  });
});
