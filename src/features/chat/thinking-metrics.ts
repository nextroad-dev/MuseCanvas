/**
 * Display-only metrics for the thinking block: a rough token estimate, the eased
 * transitions used by the auto-follow scroll, and the animated token counter.
 *
 * Nothing here is used for billing, context budgeting or persistence — the real
 * token usage always comes from the provider (`Message.usage.reasoningTokens`).
 */
import { useEffect, useRef, useState } from 'react'
import { prefersReducedMotion } from '@/components/ui/overlay-portal'

const CJK_RANGES: readonly (readonly [number, number])[] = [
  [0x3000, 0x303f], // CJK punctuation
  [0x3400, 0x4dbf], // CJK extension A
  [0x4e00, 0x9fff], // CJK unified ideographs
  [0xf900, 0xfaff], // CJK compatibility ideographs
  [0xff00, 0xffef], // full-width forms
]

function isCjkCodePoint(code: number): boolean {
  return CJK_RANGES.some(([start, end]) => code >= start && code <= end)
}

/**
 * Rough token estimate for streaming reasoning text: CJK / full-width characters count
 * one token each, other non-whitespace characters count one token per four characters.
 * Real tokenizers differ, so the UI always marks this value with `≈`.
 */
export function estimateTokens(text: string): number {
  let cjk = 0
  let other = 0
  for (const character of text) {
    const code = character.codePointAt(0)
    if (code === undefined) continue
    if (isCjkCodePoint(code)) cjk += 1
    else if (!/\s/.test(character)) other += 1
  }
  return cjk + Math.ceil(other / 4)
}

/**
 * Provider usage only reports a single message-level `reasoningTokens` total.
 * Use that exact count only when the message contains a single thinking block;
 * for multi-step thinking blocks, return `null` so each block estimates its own
 * content independently instead of repeating the same total across every block.
 */
export function resolveBlockReasoningTokens(
  thinkingBlockCount: number,
  totalReasoningTokens: number | null | undefined,
): number | null {
  if (thinkingBlockCount !== 1) return null
  return typeof totalReasoningTokens === 'number' && totalReasoningTokens > 0
    ? totalReasoningTokens
    : null
}

/** Ease-out cubic step (0 → 1) used by the token counter. */
export function easeOutCubic(progress: number): number {
  const clamped = Math.min(1, Math.max(0, progress))
  return 1 - (1 - clamped) ** 3
}

/** Value shown at `progress` (0..1) while tweening from `from` to `to`. */
export function tweenValue(from: number, to: number, progress: number): number {
  return from + (to - from) * easeOutCubic(progress)
}

/** Tween duration in milliseconds: short hops settle fast, long hops stay readable. */
export function tweenDurationMs(delta: number): number {
  const magnitude = Math.abs(delta)
  if (magnitude < 1) return 0
  return Math.min(480, 160 + Math.sqrt(magnitude) * 12)
}

/** Per-frame approach factor for the auto-follow scroll. */
export const SCROLL_FOLLOW_FACTOR = 0.28

/** Remaining distance (px) below which the eased scroll snaps onto the bottom. */
export const SCROLL_SNAP_DISTANCE = 1

/** Next `scrollTop` when easing toward the bottom of a scroll container. */
export function easeScrollTop(
  current: number,
  target: number,
  factor: number = SCROLL_FOLLOW_FACTOR,
): number {
  const next = current + (target - current) * factor
  return Math.abs(target - next) < SCROLL_SNAP_DISTANCE ? target : next
}

/**
 * Number that eases toward `target` instead of jumping. While a tween is running a new
 * target simply retargets it, so streaming updates never restart the animation.
 * With reduced motion enabled the value follows the target immediately.
 */
export function useAnimatedNumber(target: number): number {
  const [display, setDisplay] = useState(target)
  const displayRef = useRef(target)
  const frameRef = useRef<number | null>(null)
  const tweenRef = useRef<{ from: number; to: number; startAt: number; duration: number } | null>(
    null,
  )

  useEffect(() => {
    const from = displayRef.current
    const delta = target - from
    if (prefersReducedMotion() || Math.abs(delta) < 1) {
      tweenRef.current = null
      displayRef.current = target
      setDisplay(target)
      return
    }
    tweenRef.current = {
      from,
      to: target,
      startAt: performance.now(),
      duration: tweenDurationMs(delta),
    }
    if (frameRef.current !== null) return
    const step = (timestamp: number) => {
      const tween = tweenRef.current
      if (!tween) {
        frameRef.current = null
        return
      }
      const progress =
        tween.duration <= 0 ? 1 : Math.min(1, Math.max(0, (timestamp - tween.startAt) / tween.duration))
      const value = progress >= 1 ? tween.to : tweenValue(tween.from, tween.to, progress)
      const rounded = Math.round(value)
      displayRef.current = rounded
      setDisplay(rounded)
      if (progress >= 1) {
        tweenRef.current = null
        frameRef.current = null
        return
      }
      frameRef.current = requestAnimationFrame(step)
    }
    frameRef.current = requestAnimationFrame(step)
  }, [target])

  useEffect(
    () => () => {
      if (frameRef.current !== null) cancelAnimationFrame(frameRef.current)
      frameRef.current = null
      tweenRef.current = null
    },
    [],
  )

  return display
}
