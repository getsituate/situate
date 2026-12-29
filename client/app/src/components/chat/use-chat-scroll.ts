import { nextTick, ref, watch, type Ref } from "vue";

const endThreshold = 96;
const endTolerance = 1;
const minHistoryPrefetchDistance = 160;

function endPosition(element: HTMLElement) {
  return Math.max(0, element.scrollHeight - element.clientHeight);
}

function distanceFromEnd(element: HTMLElement) {
  return endPosition(element) - element.scrollTop;
}

function pinToEnd(element: HTMLElement) {
  const end = endPosition(element);
  if (end - element.scrollTop > endTolerance) element.scrollTop = end;
}

function withinHistoryPrefetchRange(element: HTMLElement): boolean {
  const distance = Math.max(
    minHistoryPrefetchDistance,
    Math.min(endPosition(element) / 2, element.clientHeight),
  );
  return element.scrollTop <= distance;
}

export function useChatScroll(
  viewport: Readonly<Ref<HTMLElement | null>>,
  content: Readonly<Ref<HTMLElement | null>>,
  visible: Readonly<Ref<boolean>>,
  initialTop: number | undefined,
  changed: (top: number) => void,
  loadOlder?: () => void,
) {
  const awayFromEnd = ref(false);
  let initialized = false;
  let following = initialTop === undefined;
  let top = initialTop ?? 0;
  let restoreTop = initialTop;
  let height = 0;
  let width = 0;
  let contentHeight = 0;
  let anchor: { element: HTMLElement; offset: number } | undefined;
  let inputFrame: number | undefined;

  function activeViewport() {
    const element = viewport.value;
    return initialized && visible.value && element?.clientHeight
      ? element
      : undefined;
  }

  function remember(element: HTMLElement) {
    top = element.scrollTop;
    height = element.clientHeight;
    width = element.clientWidth;
    contentHeight = element.scrollHeight;
    awayFromEnd.value =
      height > 0 && contentHeight - height - top > endThreshold;
    const edge = element.getBoundingClientRect().top;
    const item = Array.from(
      content.value?.querySelectorAll<HTMLElement>(
        ".messages > :not(.work-history), .work-history > .work-history-heading, .work-history > .history-segment:not([hidden])",
      ) ?? [],
    ).find((item) => item.getBoundingClientRect().bottom > edge);
    anchor = item
      ? { element: item, offset: item.getBoundingClientRect().top - edge }
      : undefined;
    changed(restoreTop ?? top);
  }
  function resize(element: HTMLElement) {
    const clampedTop = Math.min(top, endPosition(element));
    if (element.scrollTop !== clampedTop) {
      restoreTop = undefined;
      // A stream update can move the end before the reader's scroll event arrives.
      const nearPreviousEnd =
        contentHeight - height - element.scrollTop <= endThreshold;
      following = nearPreviousEnd || distanceFromEnd(element) <= endThreshold;
    }
    if (restoreTop !== undefined) {
      element.scrollTop = restoreTop;
      if (element.scrollTop === restoreTop) {
        restoreTop = undefined;
        following = distanceFromEnd(element) <= endThreshold;
      }
    } else if (following) pinToEnd(element);
    else if (anchor && content.value?.contains(anchor.element)) {
      // A resize can arrive before the scroll event for the reader's movement.
      const pendingScrollDelta = element.scrollTop - top;
      element.scrollTop = Math.round(
        element.scrollTop +
          anchor.element.getBoundingClientRect().top -
          element.getBoundingClientRect().top -
          anchor.offset +
          pendingScrollDelta,
      );
    }
    remember(element);
  }

  function capture() {
    const element = activeViewport();
    if (!element) return;
    if (
      height !== element.clientHeight ||
      width !== element.clientWidth ||
      contentHeight !== element.scrollHeight
    ) {
      resize(element);
      return;
    }
    if (element.scrollTop === top) return;
    const movingUp = element.scrollTop < top;
    const nearEnd = distanceFromEnd(element) <= endThreshold;
    if (
      following &&
      contentHeight - height - top <= endTolerance &&
      nearEnd &&
      inputFrame === undefined
    ) {
      // The offset can change even when the observed sizes have settled.
      pinToEnd(element);
      remember(element);
      return;
    }
    restoreTop = undefined;
    following = nearEnd;
    remember(element);
    if (movingUp && withinHistoryPrefetchRange(element)) loadOlder?.();
  }

  function follow() {
    restoreTop = undefined;
    following = true;
    const element = activeViewport();
    if (!element) return;
    pinToEnd(element);
    remember(element);
  }
  function inspect(event: MouseEvent) {
    const summary = (event.target as Element).closest(
      "summary, [data-chat-disclosure]",
    );
    if (
      !summary ||
      !content.value?.contains(summary) ||
      summary.closest("[data-chat-live]")
    )
      return;
    const element = activeViewport();
    if (!element) return;
    restoreTop = undefined;
    following = false;
    remember(element);
  }

  function revealFocusedControl(event: FocusEvent) {
    const element = activeViewport();
    const target = event.target;
    if (
      !following ||
      !element ||
      !(target instanceof HTMLElement) ||
      target === element
    )
      return;

    const visibleTop =
      element.scrollTop +
      target.getBoundingClientRect().top -
      element.getBoundingClientRect().top;
    const gap = endPosition(element) - visibleTop;
    // A small focus-driven scroll would otherwise be corrected back to the end.
    if (gap <= endTolerance || gap > endThreshold) return;
    restoreTop = undefined;
    following = false;
    if (element.scrollTop > visibleTop)
      element.scrollTop = Math.floor(visibleTop);
    remember(element);
  }

  function noteScrollInput() {
    if (!activeViewport() || inputFrame !== undefined) return;
    inputFrame = requestAnimationFrame(() => {
      inputFrame = undefined;
    });
  }

  function wheel(event: WheelEvent) {
    if (event.deltaY === 0 || event.ctrlKey) return;
    noteScrollInput();
    const element = activeViewport();
    if (event.deltaY < 0 && element && withinHistoryPrefetchRange(element))
      loadOlder?.();
  }

  watch(
    [viewport, content, visible],
    async ([element, body, shown], _previous, cleanup) => {
      let active = true;
      let observer: ResizeObserver | undefined;
      let frame: number | undefined;
      cleanup(() => {
        active = false;
        observer?.disconnect();
        if (frame !== undefined) cancelAnimationFrame(frame);
        if (inputFrame !== undefined) cancelAnimationFrame(inputFrame);
        inputFrame = undefined;
      });
      if (!element || !body || !shown) return;
      await nextTick();
      if (!active) return;
      element.scrollTop = following
        ? endPosition(element)
        : (restoreTop ?? top);
      initialized = true;
      if (element.clientHeight) resize(element);
      else remember(element);
      if (typeof ResizeObserver !== "undefined") {
        observer = new ResizeObserver(() => {
          if (!active || frame !== undefined) return;
          frame = requestAnimationFrame(() => {
            frame = undefined;
            if (active && element.clientHeight) resize(element);
          });
        });
        observer.observe(element);
        observer.observe(body);
      }
    },
    { flush: "post" },
  );

  return {
    awayFromEnd,
    capture,
    follow,
    inspect,
    noteScrollInput,
    revealFocusedControl,
    wheel,
  };
}
