import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  distanceFromBottom,
  resolveQuantizedStep,
  resolveScrollEvent,
  resolveWheelIntent,
  shouldAbortAnimationBeforeWrite,
  type AutoScrollSnapshot,
} from '@/features/chat/auto-scroll'
import { easeScrollTop } from '@/features/chat/thinking-metrics'

const chatPane = readFileSync(join(process.cwd(), 'src', 'features', 'chat', 'chat-pane.tsx'), 'utf8')

describe('auto-scroll state resolution', () => {
  it('keeps sticking when programmatic eased scroll fires onScroll far from bottom (>24px burst)', () => {
    // Reproduces the core regression: a 200px burst leaves >24px remaining after
    // the first easeScrollTop frame, which previously caused handleScroll to turn stick off.
    let scrollTop = 200
    const clientHeight = 256
    const scrollHeight = 656 // goal = 400, burst = +200px
    const goal = scrollHeight - clientHeight

    const next = easeScrollTop(scrollTop, goal)
    // First frame moves 28% of 200px = 56px -> 256, still 144px from bottom (>24px).
    expect(goal - next).toBeGreaterThan(24)

    const snapshot: AutoScrollSnapshot = {
      stick: true,
      lastScrollTop: next,
      lastScrollHeight: scrollHeight,
      programmaticScrollTop: next,
      animActive: true,
    }
    scrollTop = next

    const res = resolveScrollEvent(snapshot, { scrollTop, scrollHeight, clientHeight }, 24)
    expect(res.stick).toBe(true)
    expect(res.cancelAnimation).toBe(false)
    expect(res.programmaticScrollTop).toBe(next)
  })

  it('keeps following across a full sustained fast-streaming simulation without dropping stick', () => {
    let scrollTop = 0
    let scrollHeight = 256
    const clientHeight = 256
    let stick = true
    let lastScrollTop = 0
    let lastScrollHeight = scrollHeight
    let programmaticScrollTop: number | null = null
    let animActive = false

    // Simulate 30 frames of rapid reasoning streaming (+36px/frame, ~2 lines per frame).
    for (let frame = 0; frame < 30; frame += 1) {
      scrollHeight += 36
      const goal = scrollHeight - clientHeight
      animActive = true
      const next = easeScrollTop(scrollTop, goal)
      scrollTop = next
      lastScrollTop = scrollTop
      lastScrollHeight = scrollHeight
      programmaticScrollTop = scrollTop

      // Async browser scroll event fires after programmatic write.
      const res = resolveScrollEvent(
        { stick, lastScrollTop, lastScrollHeight, programmaticScrollTop, animActive },
        { scrollTop, scrollHeight, clientHeight },
        24,
      )
      stick = res.stick
      programmaticScrollTop = res.programmaticScrollTop
      expect(stick).toBe(true)
      expect(res.cancelAnimation).toBe(false)
    }

    // Stream pauses; let remaining frames settle all the way to the bottom.
    for (let frame = 0; frame < 30 && animActive; frame += 1) {
      const goal = scrollHeight - clientHeight
      const next = easeScrollTop(scrollTop, goal)
      scrollTop = next
      lastScrollTop = scrollTop
      programmaticScrollTop = scrollTop
      if (next >= goal) animActive = false

      const res = resolveScrollEvent(
        { stick, lastScrollTop, lastScrollHeight, programmaticScrollTop, animActive },
        { scrollTop, scrollHeight, clientHeight },
        24,
      )
      stick = res.stick
      programmaticScrollTop = res.programmaticScrollTop
      expect(stick).toBe(true)
    }

    expect(animActive).toBe(false)
    expect(distanceFromBottom({ scrollTop, scrollHeight, clientHeight })).toBe(0)
    expect(stick).toBe(true)
  })

  it('detaches immediately when user scrolls upward away from bottom', () => {
    const res = resolveScrollEvent(
      {
        stick: true,
        lastScrollTop: 400,
        lastScrollHeight: 656,
        programmaticScrollTop: 400,
        animActive: true,
      },
      { scrollTop: 370, scrollHeight: 656, clientHeight: 256 },
      24,
    )
    expect(res.stick).toBe(false)
    expect(res.cancelAnimation).toBe(true)
    expect(res.programmaticScrollTop).toBeNull()
  })

  it('detaches even on a small upward scroll (< threshold) so scrolling up never fights the user', () => {
    // Moved 12px up from bottom (still < 24px threshold, but > 4px collapse margin).
    const res = resolveScrollEvent(
      {
        stick: true,
        lastScrollTop: 400,
        lastScrollHeight: 656,
        programmaticScrollTop: null,
        animActive: false,
      },
      { scrollTop: 388, scrollHeight: 656, clientHeight: 256 },
      24,
    )
    expect(res.stick).toBe(false)
    expect(res.cancelAnimation).toBe(true)
  })

  it('re-attaches and arms settle animation when user manually scrolls back to bottom', () => {
    const res = resolveScrollEvent(
      {
        stick: false,
        lastScrollTop: 120,
        lastScrollHeight: 656,
        programmaticScrollTop: null,
        animActive: false,
      },
      { scrollTop: 386, scrollHeight: 656, clientHeight: 256 }, // distance = 14px <= 24px
      24,
    )
    expect(res.stick).toBe(true)
    expect(res.shouldReengageAnimation).toBe(true)

    // Subsequent large reasoning burst stays attached.
    const nextGoal = 900 - 256
    const stepped = easeScrollTop(386, nextGoal)
    const afterBurst = resolveScrollEvent(
      {
        stick: true,
        lastScrollTop: stepped,
        lastScrollHeight: 900,
        programmaticScrollTop: stepped,
        animActive: true,
      },
      { scrollTop: stepped, scrollHeight: 900, clientHeight: 256 },
      24,
    )
    expect(afterBurst.stick).toBe(true)
    expect(afterBurst.cancelAnimation).toBe(false)
  })

  it('preserves stick when content collapses and browser clamps scrollTop downward at bottom', () => {
    // Outer ChatPane when an earlier ThinkingBlock collapses by 256px.
    const res = resolveScrollEvent(
      {
        stick: true,
        lastScrollTop: 500,
        lastScrollHeight: 1000,
        programmaticScrollTop: null,
        animActive: false,
      },
      { scrollTop: 244, scrollHeight: 744, clientHeight: 500 },
      48,
    )
    expect(res.stick).toBe(true)
    expect(res.cancelAnimation).toBe(false)
  })

  it('does not detach if already following and layout grew without user scrolling up', () => {
    const res = resolveScrollEvent(
      {
        stick: true,
        lastScrollTop: 400,
        lastScrollHeight: 900,
        programmaticScrollTop: null,
        animActive: false,
      },
      { scrollTop: 400, scrollHeight: 1080, clientHeight: 500 },
      48,
    )
    expect(res.stick).toBe(true)
    expect(res.shouldReengageAnimation).toBe(true)
  })

  it('stays detached when user scrolls down partway while still above the bottom threshold', () => {
    const res = resolveScrollEvent(
      {
        stick: false,
        lastScrollTop: 100,
        lastScrollHeight: 1000,
        programmaticScrollTop: null,
        animActive: false,
      },
      { scrollTop: 250, scrollHeight: 1000, clientHeight: 500 },
      48,
    )
    expect(res.stick).toBe(false)
    expect(res.shouldReengageAnimation).toBe(false)
  })
})

describe('wheel intent & pre-write guards', () => {
  it('detaches on upward wheel when scrollable and attaches on downward wheel at bottom', () => {
    expect(resolveWheelIntent(-80, { scrollTop: 200, scrollHeight: 800, clientHeight: 256 }, 24)).toBe('detach')
    // No scrollable upward room (already at top / not overflowing): do not prematurely detach.
    expect(resolveWheelIntent(-80, { scrollTop: 0, scrollHeight: 200, clientHeight: 256 }, 24)).toBe('none')
    // Wheeling down while already at bottom (browser fires no scroll event) re-attaches.
    expect(resolveWheelIntent(60, { scrollTop: 544, scrollHeight: 800, clientHeight: 256 }, 24)).toBe('attach')
    // Wheeling down while far from bottom does not prematurely re-attach.
    expect(resolveWheelIntent(60, { scrollTop: 100, scrollHeight: 800, clientHeight: 256 }, 24)).toBe('none')
  })

  it('aborts rAF step before writing if user dragged scrollTop upward in the same frame', () => {
    expect(
      shouldAbortAnimationBeforeWrite(340, 380, { scrollTop: 340, scrollHeight: 800, clientHeight: 256 }),
    ).toBe(true)
    // Clamped at bottom after shrink is NOT an upward drag.
    expect(
      shouldAbortAnimationBeforeWrite(244, 500, { scrollTop: 244, scrollHeight: 744, clientHeight: 500 }),
    ).toBe(false)
    // Normal unchanged scrollTop proceeds.
    expect(
      shouldAbortAnimationBeforeWrite(380, 380, { scrollTop: 380, scrollHeight: 800, clientHeight: 256 }),
    ).toBe(false)
  })
})

describe('quantized scrollTop progression (100% DPI & subpixel clamp)', () => {
  it('bumps forward by at least 1px when integer truncation stalls easeScrollTop', () => {
    // At 97 -> 100, easeScrollTop returns 97.84 which integer scrollTop truncates back to 97.
    const next = easeScrollTop(97, 100)
    expect(next).toBeGreaterThan(97)
    expect(next).toBeLessThan(98)

    const step = resolveQuantizedStep(97, next, 97, 100)
    expect(step.fallbackTarget).toBe(98)
    expect(step.reachedEnd).toBe(false)
  })

  it('terminates cleanly once target reaches goal', () => {
    const step = resolveQuantizedStep(99, 100, 100, 100)
    expect(step.fallbackTarget).toBeNull()
    expect(step.reachedEnd).toBe(true)
  })
})

describe('chat-pane wiring', () => {
  it('wires resolveScrollEvent, resolveWheelIntent, and ResizeObserver for both containers', () => {
    expect(chatPane).toContain('resolveScrollEvent(')
    expect(chatPane).toContain('resolveWheelIntent(')
    expect(chatPane).toContain('hasScrollableDescendantInDirection(')
    expect(chatPane).toContain('new ResizeObserver(')
    expect(chatPane).toContain('onWheel={onWheel}')
    expect(chatPane).toContain('onWheel={handleWheel}')
  })
})
