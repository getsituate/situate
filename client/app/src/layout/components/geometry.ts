import type { LayoutNode } from "../tree";

const gap = 10;

type Size = { width: number; height: number };
export type LayoutBox = Size & { x: number; y: number };

type Placement = { id: string; box: LayoutBox } & (
  | { kind: "pane" }
  | {
      kind: "divider";
      axis: "row" | "column";
      first: LayoutNode;
      min: number;
      max: number;
      total: number;
      value: number;
    }
);

export function dimensions(node: LayoutNode): Size {
  if (node.kind === "pane") return { width: 280, height: 240 };
  const a = dimensions(node.first);
  const b = dimensions(node.second);
  return node.axis === "row"
    ? { width: a.width + b.width + gap, height: Math.max(a.height, b.height) }
    : { width: Math.max(a.width, b.width), height: a.height + b.height + gap };
}

export type DisplayDivision = {
  axis: "row" | "column";
  start: number;
  end: number;
};
export function displayDivision(
  value: string | undefined,
): DisplayDivision | "flat" | undefined {
  if (value === "flat") return value;
  const [axis, start, end] = value?.split(":") ?? [];
  if (
    (axis !== "x" && axis !== "y") ||
    !Number.isFinite(Number(start)) ||
    !Number.isFinite(Number(end)) ||
    Number(end) <= Number(start)
  )
    return;
  return {
    axis: axis === "x" ? "row" : "column",
    start: Number(start),
    end: Number(end),
  };
}

export function tabBarInsets(
  area: LayoutBox,
  display: ReturnType<typeof displayDivision>,
  bar: string | undefined,
) {
  if (!display || !bar || area.x !== 0) return;
  const values = bar.split(":");
  if (
    values.length !== 4 ||
    values.some((v) => !v || !Number.isFinite(Number(v)))
  )
    return;
  const [width, start, end, top] = values.map(Number);
  if (
    width !== area.width ||
    start < 0 ||
    end > width ||
    top < 0 ||
    end - start < 660
  )
    return;
  const left = start;
  const right = width - end;
  if (!left && !right) return;
  // A single pane can put both tab actions and pane controls after the fold.
  if (
    display !== "flat" &&
    (display.axis !== "row" ||
      display.start - left < 300 ||
      end - display.end < 300)
  )
    return;
  return { left, right, top };
}

export type FixedSplit = { first: number; second: number };

export function mobilePresentation(
  layout: LayoutNode | undefined,
  area: LayoutBox,
  display: ReturnType<typeof displayDivision>,
): {
  narrow: boolean;
  split?: FixedSplit;
  bookEdge?: number;
  left?: number;
  right?: number;
} {
  const compact = { narrow: true };
  if (!display) return compact;
  const fold = display === "flat" ? undefined : display;
  const vertical = fold?.axis === "row";
  const end = area.x + area.width;
  if (vertical && fold.start <= area.x && fold.end > area.x)
    return { ...compact, left: fold.end - area.x };
  if (vertical && fold.end >= end && fold.start < end)
    return { ...compact, right: end - fold.start };
  if (area.width < 660) return compact;
  const wide = {
    narrow: false,
    bookEdge: vertical ? fold.start - area.x : undefined,
  };
  if (!layout || layout.kind === "pane") return wide;

  // Insets of the tiled canvas: tab header and layout-scroll padding.
  const canvas = {
    x: area.x + 18,
    y: area.y + 56 + 12,
    width: area.width - 36,
    height: area.height - 56 - 24,
  };
  const minimum = dimensions(layout);
  if (minimum.width > canvas.width || minimum.height > canvas.height)
    return compact;
  if (!fold || fold.axis !== layout.axis) return wide;
  const length = vertical ? "width" : "height";
  const origin = vertical ? canvas.x : canvas.y;
  const first = fold.start - origin;
  const second = fold.end - origin;
  if (
    first < dimensions(layout.first)[length] ||
    canvas[length] - second < dimensions(layout.second)[length]
  )
    return compact;
  return { ...wide, split: { first, second } };
}

export function projectLayout(
  root: LayoutNode,
  size: Size,
  minimum: Size,
  preview: ReadonlyMap<string, number>,
  fixed?: FixedSplit,
): Placement[] {
  const placements: Placement[] = [];
  function place(node: LayoutNode, box: LayoutBox) {
    if (node.kind === "pane") {
      placements.push({ kind: "pane", id: node.id, box });
      return;
    }
    const row = node.axis === "row";
    const length = row ? "width" : "height";
    const start = row ? "x" : "y";
    if (node === root && fixed) {
      place(node.first, { ...box, [length]: fixed.first });
      place(node.second, {
        ...box,
        [start]: fixed.second,
        [length]: Math.max(0, box[length] - fixed.second),
      });
      return;
    }
    const min = dimensions(node.first)[length];
    const total = box[length] - gap;
    const max = total - dimensions(node.second)[length];
    const value = Math.max(
      min,
      Math.min(max, total * (preview.get(node.id) ?? node.ratio)),
    );
    place(node.first, { ...box, [length]: value });
    placements.push({
      kind: "divider",
      id: node.id,
      axis: node.axis,
      first: node.first,
      box: { ...box, [start]: box[start] + value, [length]: gap },
      min,
      max,
      total,
      value,
    });
    place(node.second, {
      ...box,
      [start]: box[start] + value + gap,
      [length]: total - value,
    });
  }
  place(root, {
    x: 0,
    y: 0,
    width: Math.max(size.width, minimum.width),
    height: Math.max(size.height, minimum.height),
  });
  return placements;
}
