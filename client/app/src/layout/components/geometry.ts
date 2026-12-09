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

export function projectLayout(
  root: LayoutNode,
  size: Size,
  minimum: Size,
  preview: ReadonlyMap<string, number>,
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
