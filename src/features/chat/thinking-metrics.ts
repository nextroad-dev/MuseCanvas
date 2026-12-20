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

function countTokenUnits(text: string): { cjk: number; other: number } {
  let cjk = 0
  let other = 0
  for (const character of text) {
    const code = character.codePointAt(0)
    if (code === undefined) continue
    if (isCjkCodePoint(code)) cjk += 1
    else if (!/\s/.test(character)) other += 1
  }
  return { cjk, other }
}

/**
 * Rough token estimate for streaming reasoning text: CJK / full-width characters count
 * one token each, other non-whitespace characters count one token per four characters.
 * Real tokenizers differ, so the UI always marks this value with `≈`.
 */
export function estimateTokens(text: string): number {
  const { cjk, other } = countTokenUnits(text)
  return cjk + Math.ceil(other / 4)
}

export interface TokenEstimateCache {
  text: string
  cjk: number
  other: number
  tokens: number
}

/**
 * Prefix-incremental token estimator for streaming reasoning text.
 * Scans only the newly appended suffix when `text` extends `previous.text`, avoiding
 * O(N^2) full rescans across streaming chunks while matching `estimateTokens(text)` exactly.
 */
export function estimateTokensIncremental(
  text: string,
  previous: TokenEstimateCache | null,
): TokenEstimateCache {
  if (previous && previous.text === text) {
    return previous
  }
  if (
    previous &&
    previous.text.length > 0 &&
    text.length > previous.text.length &&
    text.startsWith(previous.text)
  ) {
    const lastUnit = previous.text.charCodeAt(previous.text.length - 1)
    const endsWithHighSurrogate = lastUnit >= 0xd800 && lastUnit <= 0xdbff
    if (!endsWithHighSurrogate) {
      const delta = countTokenUnits(text.slice(previous.text.length))
      const cjk = previous.cjk + delta.cjk
      const other = previous.other + delta.other
      return { text, cjk, other, tokens: cjk + Math.ceil(other / 4) }
    }
  }
  const { cjk, other } = countTokenUnits(text)
  return { text, cjk, other, tokens: cjk + Math.ceil(other / 4) }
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

/** Exponential smoothing time constant (ms) for frame-rate-independent number tracking. */
export const ANIMATED_NUMBER_TAU_MS = 90

/** Threshold below which the smoothed value snaps directly to the target. */
export const ANIMATED_NUMBER_SNAP_EPSILON = 0.5

/** Maximum single-frame dt (ms) integrated under normal playback. */
const ANIMATED_NUMBER_MAX_DT_MS = 100

/** Frame gap (ms) above which we assume background resume and converge immediately. */
const ANIMATED_NUMBER_JUMP_DT_MS = 500

export interface AnimatedNumberStep {
  value: number
  settled: boolean
}

/**
 * Pure frame-rate-independent exponential approach step.
 * Uses only the rAF delta `dtMs` (never mixed with `performance.now()`), preserves
 * fractional progress across frames, and snaps cleanly once within 0.5 of `target`
 * or after a long background/minimized pause.
 */
export function stepAnimatedNumber(
  current: number,
  target: number,
  dtMs: number,
): AnimatedNumberStep {
  if (!Number.isFinite(target)) {
    return { value: Number.isFinite(current) ? current : 0, settled: true }
  }
  if (!Number.isFinite(current) || Math.abs(target - current) < ANIMATED_NUMBER_SNAP_EPSILON) {
    return { value: target, settled: true }
  }
  if (Number.isFinite(dtMs) && dtMs > ANIMATED_NUMBER_JUMP_DT_MS) {
    return { value: target, settled: true }
  }
  const clampedDt = Number.isFinite(dtMs)
    ? Math.min(ANIMATED_NUMBER_MAX_DT_MS, Math.max(1, dtMs))
    : 16.67
  const alpha = 1 - Math.exp(-clampedDt / ANIMATED_NUMBER_TAU_MS)
  const next = current + (target - current) * alpha
  if (Math.abs(target - next) < ANIMATED_NUMBER_SNAP_EPSILON) {
    return { value: target, settled: true }
  }
  return { value: next, settled: false }
}

/**
 * Number that smoothly approaches `target` instead of jumping.
 * Keeps a continuous floating-point internal value driven strictly by rAF frame deltas
 * so streaming target updates never reset progress or stall at rounded integers.
 * With reduced motion enabled the value follows the target immediately.
 */
export function useAnimatedNumber(target: number): number {
  const [display, setDisplay] = useState(target)
  const currentRef = useRef(target)
  const targetRef = useRef(target)
  const lastDisplayRef = useRef(target)
  const lastTimeRef = useRef<number | null>(null)
  const frameRef = useRef<number | null>(null)

  useEffect(() => {
    targetRef.current = target
    if (
      prefersReducedMotion() ||
      Math.abs(target - currentRef.current) < ANIMATED_NUMBER_SNAP_EPSILON
    ) {
      if (frameRef.current !== null) {
        cancelAnimationFrame(frameRef.current)
        frameRef.current = null
      }
      lastTimeRef.current = null
      currentRef.current = target
      const rounded = Math.round(target)
      if (rounded !== lastDisplayRef.current) {
        lastDisplayRef.current = rounded
        setDisplay(rounded)
      }
      return
    }
    if (frameRef.current !== null) return
    const step = (timestamp: number) => {
      const rawDt = lastTimeRef.current === null ? 16.67 : timestamp - lastTimeRef.current
      lastTimeRef.current = timestamp
      const { value, settled } = stepAnimatedNumber(currentRef.current, targetRef.current, rawDt)
      currentRef.current = value
      const rounded = Math.round(value)
      if (rounded !== lastDisplayRef.current) {
        lastDisplayRef.current = rounded
        setDisplay(rounded)
      }
      if (settled) {
        frameRef.current = null
        lastTimeRef.current = null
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
      lastTimeRef.current = null
    },
    [],
  )

  return display
}
