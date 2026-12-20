import { describe, expect, it } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import {
  easeOutCubic,
  easeScrollTop,
  estimateTokens,
  estimateTokensIncremental,
  resolveBlockReasoningTokens,
  SCROLL_FOLLOW_FACTOR,
  stepAnimatedNumber,
  tweenDurationMs,
  tweenValue,
  type TokenEstimateCache,
} from '@/features/chat/thinking-metrics'

const chatPane = readFileSync(join(process.cwd(), 'src', 'features', 'chat', 'chat-pane.tsx'), 'utf8')

describe('thinking token estimate', () => {
  it('counts CJK and full-width characters as one token each', () => {
    expect(estimateTokens('思考中')).toBe(3)
    expect(estimateTokens('，。！')).toBe(3)
    expect(estimateTokens('')).toBe(0)
  })

  it('counts other non-whitespace characters as one token per four characters', () => {
    expect(estimateTokens('abcd')).toBe(1)
    expect(estimateTokens('abcde')).toBe(2)
    expect(estimateTokens('a b c d')).toBe(1)
  })

  it('mixes both rules and never returns a negative or fractional value', () => {
    const value = estimateTokens('我在读 token streaming 的输出')
    expect(Number.isInteger(value)).toBe(true)
    expect(value).toBe(estimateTokens('我在读 token streaming 的输出'))
    // 4 CJK characters + 16 latin letters → 4 + 4
    expect(estimateTokens('中文中文abcdabcdabcdabcd')).toBe(8)
  })
})

describe('token counter tween', () => {
  it('eases out and lands exactly on the target', () => {
    expect(easeOutCubic(0)).toBe(0)
    expect(easeOutCubic(1)).toBe(1)
    expect(easeOutCubic(-1)).toBe(0)
    expect(easeOutCubic(2)).toBe(1)
    expect(easeOutCubic(0.5)).toBeCloseTo(0.875, 5)
    expect(tweenValue(0, 100, 0)).toBe(0)
    expect(tweenValue(0, 100, 1)).toBe(100)
    expect(tweenValue(100, 0, 0.5)).toBeCloseTo(12.5, 5)
  })

  it('keeps the tween duration bounded and skips sub-token hops', () => {
    expect(tweenDurationMs(0)).toBe(0)
    expect(tweenDurationMs(0.4)).toBe(0)
    expect(tweenDurationMs(1)).toBeGreaterThanOrEqual(160)
    expect(tweenDurationMs(1)).toBeLessThanOrEqual(480)
    expect(tweenDurationMs(1_000_000)).toBe(480)
  })
})

describe('auto-follow scroll easing', () => {
  it('approaches the bottom monotonically and snaps when close enough', () => {
    expect(easeScrollTop(0, 100)).toBeCloseTo(100 * SCROLL_FOLLOW_FACTOR, 5)
    expect(easeScrollTop(0, 100)).toBeLessThan(100)
    expect(easeScrollTop(90, 100)).toBeCloseTo(92.8, 5)
    expect(easeScrollTop(99.9, 100)).toBe(100)
    expect(easeScrollTop(100, 100)).toBe(100)
    // Repeated frames converge on the target instead of oscillating past it.
    let position = 0
    for (let frame = 0; frame < 20; frame += 1) position = easeScrollTop(position, 100)
    expect(position).toBe(100)
  })

  it('supports a custom factor', () => {
    expect(easeScrollTop(0, 100, 1)).toBe(100)
    expect(easeScrollTop(0, 100, 0)).toBe(0)
  })
})

describe('thinking block wiring', () => {
  it('shows the token unit instead of the character unit', () => {
    expect(chatPane).toContain('token')
    expect(chatPane).not.toContain('toLocaleString()} 字')
    expect(chatPane).not.toContain('charCount')
  })

  it('marks estimated tokens and prefers the provider value once the stream ends', () => {
    expect(chatPane).toContain("hasRealTokens ? '' : '≈ '")
    expect(chatPane).toContain('m.usage?.reasoningTokens ?? null')
  })

  it('no longer snaps the scroll container to the bottom in one jump', () => {
    expect(chatPane).toContain('easeScrollTop(node.scrollTop, goal)')
    expect(chatPane).not.toContain('el.scrollTop = el.scrollHeight\n  }, [open, isThinking, reasoning]')
  })

  it('animates the token number and honours reduced motion', () => {
    expect(chatPane).toContain('useAnimatedNumber(targetTokens)')
    expect(chatPane).toContain('prefersReducedMotion()')
  })
})

describe('multi-step thinking block token deduplication', () => {
  it('uses the provider total only when there is a single thinking block', () => {
    expect(resolveBlockReasoningTokens(1, 6703)).toBe(6703)
  })

  it('returns null for multiple thinking blocks so each estimates independently', () => {
    expect(resolveBlockReasoningTokens(2, 6703)).toBeNull()
    expect(resolveBlockReasoningTokens(3, 6703)).toBeNull()
  })

  it('returns null for zero/empty counts or missing totals', () => {
    expect(resolveBlockReasoningTokens(0, 6703)).toBeNull()
    expect(resolveBlockReasoningTokens(1, 0)).toBeNull()
    expect(resolveBlockReasoningTokens(1, null)).toBeNull()
    expect(resolveBlockReasoningTokens(1, undefined)).toBeNull()
  })
})

describe('streaming animated number (anti-stall regression)', () => {
  it('advances monotonically across 60Hz/120Hz/144Hz/240Hz and 25ms stutter frames without stalling at 1', () => {
    const frameIntervals = [16.67, 8.33, 6.94, 4.17, 25]
    const chunkIntervals = [10, 16]

    for (const dtMs of frameIntervals) {
      for (const chunkMs of chunkIntervals) {
        let current = 1
        let target = 1
        let elapsed = 0
        let lastDisplay = 1
        let maxDisplay = 1

        // 800ms of continuous +1 token streaming starting from 1 token.
        while (elapsed < 800) {
          elapsed += dtMs
          target = 1 + Math.floor(elapsed / chunkMs)
          const step = stepAnimatedNumber(current, target, dtMs)
          expect(Number.isFinite(step.value)).toBe(true)
          expect(step.value).toBeGreaterThanOrEqual(current)
          current = step.value
          const display = Math.round(current)
          expect(display).toBeGreaterThanOrEqual(lastDisplay)
          lastDisplay = display
          maxDisplay = Math.max(maxDisplay, display)
        }

        // Must never stall at 1 token and must keep up well into the stream.
        expect(maxDisplay).toBeGreaterThan(Math.floor(target * 0.6))

        // After streaming stops, converges cleanly to the exact final target.
        let settled = false
        for (let i = 0; i < 200 && !settled; i += 1) {
          const step = stepAnimatedNumber(current, target, dtMs)
          expect(step.value).toBeGreaterThanOrEqual(current)
          current = step.value
          settled = step.settled
        }
        expect(settled).toBe(true)
        expect(current).toBe(target)
      }
    }
  })

  it('guards against non-positive dt, NaN dt, and long background resume pauses', () => {
    // Non-positive dt (clock jitter / duplicate rAF timestamp): still advances monotonically without NaN or stall.
    const zeroDt = stepAnimatedNumber(1, 10, 0)
    expect(Number.isFinite(zeroDt.value)).toBe(true)
    expect(zeroDt.value).toBeGreaterThan(1)
    expect(zeroDt.value).toBeLessThanOrEqual(10)

    const negDt = stepAnimatedNumber(1, 10, -18.8)
    expect(Number.isFinite(negDt.value)).toBe(true)
    expect(negDt.value).toBeGreaterThan(1)

    const nanDt = stepAnimatedNumber(1, 10, Number.NaN)
    expect(Number.isFinite(nanDt.value)).toBe(true)
    expect(nanDt.value).toBeGreaterThan(1)

    // Background tab / minimized resume (dt = 5000ms): snaps straight to target without lag or NaN.
    const resumed = stepAnimatedNumber(1, 420, 5000)
    expect(resumed).toEqual({ value: 420, settled: true })
  })
})

describe('incremental token estimation parity', () => {
  it('matches full estimateTokens on every chunk of mixed CJK, ASCII, whitespace, and emoji streams', () => {
    const chunks = [
      '思',
      '考过程：',
      'analyzing ',
      'token ',
      'streaming',
      '性能问题，',
      '包含 12345 与 ',
      '🚀',
      '🎉',
      ' 以及多行\n\t缩进文本',
      'abcdefg',
      '中文混合XYZ!',
    ]
    let full = ''
    let cache: TokenEstimateCache | null = null
    for (const chunk of chunks) {
      full += chunk
      cache = estimateTokensIncremental(full, cache)
      expect(cache.tokens).toBe(estimateTokens(full))
    }

    // Identical input returns cached object in O(1).
    const same = estimateTokensIncremental(full, cache)
    expect(same).toBe(cache)

    // Replaced non-prefix text falls back cleanly and matches full estimateTokens.
    const resetText = '全新的思考文本 hello'
    const resetCache = estimateTokensIncremental(resetText, cache)
    expect(resetCache.tokens).toBe(estimateTokens(resetText))

    // Split UTF-16 surrogate pair across chunk boundary still produces exact parity.
    const rocket = '🚀'
    const hiCache = estimateTokensIncremental(rocket.slice(0, 1), null)
    const fullRocketCache = estimateTokensIncremental(rocket, hiCache)
    expect(fullRocketCache.tokens).toBe(estimateTokens(rocket))
  })
})
