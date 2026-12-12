export interface Rectangle {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

const margin = 12;
const gap = 14;

function clamp(value: number, min: number, max: number) {
  return Math.min(Math.max(value, min), Math.max(min, max));
}

export function spotlight(
  bounds: Rectangle,
  anchor: Rectangle,
  padding = 4,
): Rectangle {
  return {
    left: Math.max(bounds.left, anchor.left - padding),
    top: Math.max(bounds.top, anchor.top - padding),
    right: Math.min(bounds.right, anchor.right + padding),
    bottom: Math.min(bounds.bottom, anchor.bottom + padding),
  };
}

export function visibleSpotlight(
  bounds: Rectangle,
  anchor?: Rectangle,
  padding?: number,
) {
  if (
    !anchor ||
    anchor.right <= bounds.left ||
    anchor.left >= bounds.right ||
    anchor.bottom <= bounds.top ||
    anchor.top >= bounds.bottom
  )
    return null;
  return spotlight(bounds, anchor, padding);
}

export function placeGuide(
  bounds: Rectangle,
  anchor: Rectangle | null,
  size: { width: number; height: number },
  reading: boolean,
) {
  const left = bounds.left + margin;
  const top = bounds.top + margin;
  const right = bounds.right - margin;
  const bottom = bounds.bottom - margin;
  const width = Math.min(size.width, right - left);
  const maxHeight = bottom - top;
  const height = Math.min(size.height, maxHeight);
  if (!anchor)
    return {
      x: (left + right - width) / 2,
      y: (top + bottom - height) / 2,
      maxHeight,
    };

  const across = clamp(anchor.left, left, right - width);
  const alongside = clamp(anchor.top, top, bottom - height);
  if (anchor.right + gap + width <= right)
    return { x: anchor.right + gap, y: alongside, maxHeight };
  if (anchor.left - gap - width >= left)
    return { x: anchor.left - gap - width, y: alongside, maxHeight };

  const below = bottom - anchor.bottom - gap;
  const above = anchor.top - gap - top;
  if (below >= height) return { x: across, y: anchor.bottom + gap, maxHeight };
  if (above >= height)
    return { x: across, y: anchor.top - gap - height, maxHeight };
  if (reading || Math.max(above, below) <= 0)
    return { x: right - width, y: bottom - height, maxHeight };
  return below >= above
    ? { x: across, y: anchor.bottom + gap, maxHeight: below }
    : { x: across, y: top, maxHeight: above };
}
