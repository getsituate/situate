import "./popup-bounds.css";

export function viewportBounds() {
  const viewport = window.visualViewport;
  const left = viewport?.offsetLeft ?? 0;
  const top = viewport?.offsetTop ?? 0;
  return {
    left,
    top,
    right: left + (viewport?.width ?? window.innerWidth),
    bottom: top + (viewport?.height ?? window.innerHeight),
  };
}

export function popupBounds(element: HTMLElement) {
  const viewport = viewportBounds();
  const style = getComputedStyle(element);
  const inset = (side: string) =>
    Number.parseFloat(style.getPropertyValue(`--situate-popup-safe-${side}`)) ||
    0;
  return {
    left: Math.max(viewport.left, inset("left")) + 8,
    top: Math.max(viewport.top, inset("top")) + 8,
    right: Math.min(viewport.right, window.innerWidth - inset("right")) - 8,
    bottom: Math.min(viewport.bottom, window.innerHeight - inset("bottom")) - 8,
  };
}
