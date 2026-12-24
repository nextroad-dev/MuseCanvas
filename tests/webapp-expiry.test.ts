import { afterEach, expect, it, mock, spyOn } from 'bun:test'
import { watchWebAppExpiry } from '@/features/artifact/webapp/expiry'

afterEach(() => { mock.restore() })

function clock() {
  let wall = 1_000
  let elapsed = 0
  const timers: { callback: () => void; delay: number }[] = []
  spyOn(Date, 'now').mockImplementation(() => wall)
  spyOn(performance, 'now').mockImplementation(() => elapsed)
  spyOn(window, 'setTimeout').mockImplementation(((callback: () => void, delay: number) => {
    timers.push({ callback, delay })
    return timers.length
  }) as typeof window.setTimeout)
  const clear = spyOn(window, 'clearTimeout').mockImplementation(() => {})
  return { timers, clear, advance: (nextWall: number, nextElapsed: number) => { wall = nextWall; elapsed = nextElapsed } }
}

it('rechecks a suspended window on resume, expires only once, and removes resume listeners on disposal', () => {
  const { timers, advance, clear } = clock()
  const expired = mock(() => {})
  const dispose = watchWebAppExpiry(11_000, expired)
  expect(timers[0]!.delay).toBe(10_000)
  advance(2_000, 1_000)
  window.dispatchEvent(new Event('focus'))
  expect(timers[1]!.delay).toBe(9_000)
  expect(clear).toHaveBeenCalledWith(1)
  advance(12_000, 11_000)
  document.dispatchEvent(new Event('visibilitychange'))
  expect(expired).toHaveBeenCalledTimes(1)
  window.dispatchEvent(new Event('focus'))
  timers[0]!.callback()
  dispose()
  expect(expired).toHaveBeenCalledTimes(1)
  expect(timers.length).toBe(2)
})

it('does not extend a capability lifetime when the system clock moves backwards', () => {
  const { timers, advance } = clock()
  const expired = mock(() => {})
  watchWebAppExpiry(11_000, expired)
  advance(-50_000, 10_001)
  timers[0]!.callback()
  expect(expired).toHaveBeenCalledTimes(1)
})

it('chunks deadlines beyond the browser timer limit and disposes without firing', () => {
  const { timers, advance, clear } = clock()
  const expired = mock(() => {})
  const dispose = watchWebAppExpiry(3_000_001_000, expired)
  expect(timers[0]!.delay).toBe(2_147_483_647)
  advance(2_147_484_647, 2_147_483_647)
  timers[0]!.callback()
  expect(timers[1]!.delay).toBe(852_516_353)
  dispose()
  expect(clear).toHaveBeenCalledWith(2)
  timers[1]!.callback()
  expect(expired).not.toHaveBeenCalled()
})

it('fails closed for invalid expiration metadata without leaving a timer', () => {
  const { timers } = clock()
  const expired = mock(() => {})
  const dispose = watchWebAppExpiry(Number.NaN, expired)
  expect(expired).toHaveBeenCalledTimes(1)
  expect(timers.length).toBe(0)
  dispose()
})
