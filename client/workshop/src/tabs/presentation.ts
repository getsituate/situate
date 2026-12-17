import { dimensions, type Layout } from "./model";

export interface PaneSpace {
  width: number;
  height: number;
  fold?: { left: number; top: number; width: number; height: number };
}

// Match the tab header and the padding around the tiled canvas in TabsView.
const header = 56;
const inline = 18;
const block = 12;

export interface PanePresentation {
  narrow: boolean;
  divider?: { first: number; gap: number };
}

export function panePresentation(
  layout: Layout | undefined,
  space: PaneSpace,
): PanePresentation {
  const { width, height, fold } = space;
  const compact = { narrow: true };
  if (width < 660) return compact;
  if (!layout || layout.kind === "pane") return { narrow: false };
  const min = dimensions(layout);
  if (
    width < min.width + 2 * inline ||
    height < min.height + header + 2 * block
  )
    return compact;

  // A bend constrains the displayed tracks, never the user's saved divider ratio.
  if (fold) {
    const row = layout.axis === "row";
    const fullBend = row ? fold.height === height : fold.width === width;
    if (fullBend) {
      const first = row ? fold.left - inline : fold.top - header - block;
      const gap = row ? fold.width : fold.height;
      const second =
        (row ? width - 2 * inline : height - header - 2 * block) - first - gap;
      const key = row ? "width" : "height";
      if (
        first < dimensions(layout.first)[key] ||
        second < dimensions(layout.second)[key]
      )
        return compact;
      return { narrow: false, divider: { first, gap } };
    }
  }
  return { narrow: false };
}
