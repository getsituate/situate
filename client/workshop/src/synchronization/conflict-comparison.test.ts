import { describe, expect, it } from "vitest";
import { compareConflictText } from "./conflict-comparison";

const context = Array.from(
  { length: 20 },
  (_, index) => `Setting ${index + 1}`,
);

describe("sync text comparison", () => {
  it("folds only unchanged lines and keeps context around both changes", () => {
    const comparison = compareConflictText({
      local: ["Old time", ...context, "Old location"],
      remote: ["New time", ...context, "New location"],
    });
    expect(comparison.changes).toBe(2);
    expect(
      comparison.parts.map(({ fold, lines }) => [fold, lines.length]),
    ).toEqual([
      [false, 1],
      [false, 3],
      [true, 14],
      [false, 3],
      [false, 1],
    ]);
    expect(comparison.parts.find(({ fold }) => fold)?.lines).toEqual(
      context
        .slice(3, -3)
        .map((text) => ({ local: text, remote: text, changed: false })),
    );
  });

  it("aligns insertions and deletions without folding differences or losing lines", () => {
    const local = [
      "# Notes",
      "",
      "Old location",
      ...context,
      "Delete this line",
      "End",
      "",
    ];
    const remote = [
      "# Notes",
      "",
      "New location",
      "New contact",
      ...context,
      "End",
      "",
    ];
    const { parts, changes } = compareConflictText({ local, remote });
    const rows = parts.flatMap(({ lines }) => lines);
    expect(changes).toBe(2);
    expect(rows.filter(({ changed }) => changed)).toMatchObject([
      { local: "Old location", remote: "New location" },
      { local: undefined, remote: "New contact" },
      { local: "Delete this line", remote: undefined },
    ]);
    expect(
      rows.map((row) => row.local).filter((text) => text !== undefined),
    ).toEqual(local);
    expect(
      rows.map((row) => row.remote).filter((text) => text !== undefined),
    ).toEqual(remote);
  });

  it("does not collapse small gaps or an identical file", () => {
    const short = compareConflictText({
      local: ["One", "Same", "Two"],
      remote: ["Three", "Same", "Four"],
    });
    const identical = compareConflictText({ local: context, remote: context });
    expect(short.parts.every(({ fold }) => !fold)).toBe(true);
    expect(identical.changes).toBe(0);
    expect(identical.parts.every(({ fold }) => !fold)).toBe(true);
  });
});
