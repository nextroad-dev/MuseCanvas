import assert from 'node:assert/strict'
import { test } from 'node:test'
import { MODAL_EXIT_MS, exitBackstopMs, exitDurationMs, parseCssTimeMs, prefersReducedMotion, readMotionEasing, readMotionMs } from './motion.ts'

test('motion values parse standard CSS units, rejecting unrecognized and non-finite values', () => {
  assert.equal(parseCssTimeMs(' 12.5ms '), 12.5)
  assert.equal(parseCssTimeMs('.15s'), 150)
  assert.equal(parseCssTimeMs('-.2s'), -200)
  assert.equal(parseCssTimeMs('1m'), null)
  assert.equal(parseCssTimeMs(`${'9'.repeat(401)}ms`), null)
  assert.equal(readMotionMs('--motion-exit', 20), 20)
  assert.equal(readMotionEasing('--ease-standard', 'linear'), 'linear')
  assert.equal(prefersReducedMotion(), false)
  assert.equal(exitDurationMs(), MODAL_EXIT_MS)
})

test('motion honors the browser tokens and reduced motion, with robust fallback on CSS failures', (t) => {
  let readStyle = () => ({ getPropertyValue: (name) => ({ '--motion-exit': '.25s', '--ease-mode': ' ease-in ' })[name] ?? '' })
  let match = (value) => ({ matches: value === '(prefers-reduced-motion: reduce)' })
  for (const [name, value] of Object.entries({
    window: { getComputedStyle: () => readStyle(), matchMedia: (name) => match(name) },
    document: { documentElement: {} },
  })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name)
    Object.defineProperty(globalThis, name, { value, configurable: true })
    t.after(() => descriptor ? Object.defineProperty(globalThis, name, descriptor) : delete globalThis[name])
  }
  assert.equal(prefersReducedMotion(), true)
  assert.equal(exitDurationMs(), 250)
  assert.equal(exitBackstopMs(), 330)
  assert.equal(exitBackstopMs(NaN), 330)
  assert.equal(exitBackstopMs(100), 180)
  assert.equal(readMotionMs('--missing', 20), 20)
  assert.equal(readMotionEasing('--ease-mode', 'linear'), 'ease-in')
  assert.equal(readMotionEasing('--missing', 'linear'), 'linear')
  readStyle = () => { throw new Error('style unavailable') }
  match = () => { throw new Error('preferences unavailable') }
  assert.equal(readMotionMs('--motion-exit', 20), 20)
  assert.equal(readMotionEasing('--ease-mode', 'linear'), 'linear')
  assert.equal(prefersReducedMotion(), false)
})
