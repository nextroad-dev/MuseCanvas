/**
 * Pure scroll-follow decision helpers shared by `ThinkingBlock` and the outer
 * `ChatPane` message list.
 *
 * Separating programmatic scroll tracking, layout-collapse clamping, and user
 * scroll intent from DOM/React hooks keeps every edge case deterministic and
 * directly unit-testable.
 */

export interface ScrollMetrics {
  scrollTop: number
  scrollHeight: number
  clientHeight: number
}

export interface AutoScrollSnapshot {
  stick: boolean
  lastScrollTop: number
  lastScrollHeight: number
  programmaticScrollTop: number | null
  animActive: boolean
}

export interface ScrollEventResolution {
  stick: boolean
  cancelAnimation: boolean
  shouldReengageAnimation: boolean
  programmaticScrollTop: number | null
}

export type WheelIntent = 'detach' | 'attach' | 'none'

export interface QuantizedStepResolution {
  fallbackTarget: number | null
  reachedEnd: boolean
}

/** Tolerance (px) when matching an asynchronous `scroll` event to our last programmatic write. */
export const PROGRAMMATIC_SCROLL_EPSILON = 1

/** Minimum upward scroll delta (px) treated as deliberate user movement. */
export const UPWARD_SCROLL_EPSILON = 1

/** Maximum distance from bottom (px) still considered clamped at the edge after content shrinks. */
export const COLLAPSE_BOTTOM_EPSILON = 4

/** Remaining distance (px) above which re-attaching at the bottom should arm the settle loop. */
export const REENGAGE_SCROLL_EPSILON = 1

export function distanceFromBottom(metrics: ScrollMetrics): number {
  return Math.max(0, metrics.scrollHeight - metrics.scrollTop - metrics.clientHeight)
}

/**
 * Classifies a `scroll` event on an auto-following container without mistaking
 * eased programmatic updates or collapsing-block clamps for user scroll-up.
 */
export function resolveScrollEvent(
  prev: AutoScrollSnapshot,
  current: ScrollMetrics,
  bottomThreshold: number,
): ScrollEventResolution {
  const dist = distanceFromBottom(current)

  // 1. Async notification of our own programmatic `scrollTop` write.
  if (
    prev.programmaticScrollTop !== null &&
    Math.abs(current.scrollTop - prev.programmaticScrollTop) <= PROGRAMMATIC_SCROLL_EPSILON
  ) {
    return {
      stick: prev.stick,
      cancelAnimation: false,
      shouldReengageAnimation: false,
      programmaticScrollTop: prev.animActive ? prev.programmaticScrollTop : null,
    }
  }

  // 2. Content shrank while pinned at bottom (e.g. a ThinkingBlock collapsed) and
  //    the browser clamped `scrollTop` downward to the new max — keep following.
  if (
    prev.stick &&
    current.scrollHeight < prev.lastScrollHeight &&
    dist <= COLLAPSE_BOTTOM_EPSILON
  ) {
    return {
      stick: true,
      cancelAnimation: false,
      shouldReengageAnimation: false,
      programmaticScrollTop: null,
    }
  }

  // 3. Genuine upward user scroll away from the bottom — pause auto-follow immediately.
  if (
    current.scrollTop < prev.lastScrollTop - UPWARD_SCROLL_EPSILON &&
    dist > COLLAPSE_BOTTOM_EPSILON
  ) {
    return {
      stick: false,
      cancelAnimation: true,
      shouldReengageAnimation: false,
      programmaticScrollTop: null,
    }
  }

  // 4. User manually scrolled down into the bottom zone — re-attach and settle to the edge.
  if (dist <= bottomThreshold) {
    return {
      stick: true,
      cancelAnimation: false,
      shouldReengageAnimation: dist > REENGAGE_SCROLL_EPSILON,
      programmaticScrollTop: null,
    }
  }

  // 5. Already following and scroll did not move upward (e.g. rapid layout growth or
  //    user scrolling down to help catch up) — never drop follow.
  if (prev.stick && current.scrollTop >= prev.lastScrollTop - UPWARD_SCROLL_EPSILON) {
    return {
      stick: true,
      cancelAnimation: false,
      shouldReengageAnimation: !prev.animActive,
      programmaticScrollTop: null,
    }
  }

  return {
    stick: false,
    cancelAnimation: false,
    shouldReengageAnimation: false,
    programmaticScrollTop: null,
  }
}

/**
 * Interprets a `wheel` gesture so upward wheeling detaches before the next rAF
 * tick and downward wheeling while already at the bottom (which emits no `scroll`
 * event) still re-engages auto-follow.
 */
export function resolveWheelIntent(
  deltaY: number,
  current: ScrollMetrics,
  bottomThreshold: number,
): WheelIntent {
  if (deltaY < 0 && current.scrollTop > 0) {
    return 'detach'
  }
  if (deltaY > 0 && distanceFromBottom(current) <= bottomThreshold) {
    return 'attach'
  }
  return 'none'
}

/**
 * Guards an active rAF step against overwriting an upward user scroll (e.g.
 * scrollbar thumb drag) that happened in the same frame before `onScroll` fired.
 */
export function shouldAbortAnimationBeforeWrite(
  nodeScrollTop: number,
  lastScrollTop: number,
  current: ScrollMetrics,
): boolean {
  return (
    nodeScrollTop < lastScrollTop - UPWARD_SCROLL_EPSILON &&
    distanceFromBottom(current) > COLLAPSE_BOTTOM_EPSILON
  )
}

/**
 * Handles integer-quantized `scrollTop` (100% DPI) and subpixel clamping at the
 * browser's true max scroll limit so an eased rAF loop always makes forward
 * progress and terminates cleanly.
 */
export function resolveQuantizedStep(
  prevTop: number,
  nextTarget: number,
  appliedTop: number,
  goal: number,
): QuantizedStepResolution {
  if (nextTarget > prevTop && appliedTop <= prevTop + 0.01) {
    const bumped = Math.min(goal, Math.max(Math.ceil(nextTarget), prevTop + 1))
    if (bumped > prevTop) {
      return { fallbackTarget: bumped, reachedEnd: false }
    }
    return { fallbackTarget: null, reachedEnd: true }
  }
  return {
    fallbackTarget: null,
    reachedEnd: nextTarget >= goal || appliedTop >= goal - 0.5,
  }
}

/**
 * Returns `true` when an element between `target` and `boundary` (exclusive) is
 * vertically scrollable and still has room to scroll in `deltaY`'s direction.
 * Used by the outer `ChatPane` so scrolling inside `ThinkingBlock` never detaches
 * the outer message list.
 */
export function hasScrollableDescendantInDirection(
  target: EventTarget | null,
  boundary: HTMLElement,
  deltaY: number,
): boolean {
  if (deltaY === 0 || !(target instanceof Element)) return false
  let node: Element | null = target
  while (node && node !== boundary) {
    if (node instanceof HTMLElement && node.scrollHeight > node.clientHeight + 1) {
      const overflowY = window.getComputedStyle(node).overflowY
      if (overflowY === 'auto' || overflowY === 'scroll' || overflowY === 'overlay') {
        if (deltaY < 0 && node.scrollTop > 0) return true
        if (deltaY > 0 && node.scrollHeight - node.scrollTop - node.clientHeight > 1) return true
      }
    }
    node = node.parentElement
  }
  return false
}
