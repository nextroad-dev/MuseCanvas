import { expect, it } from 'bun:test'
import { registerEditorLeaveGuard, requestEditorLeave } from '@/lib/editor-leave-guard'

it('coordinates cancellation, async action errors, guard ownership and nested authorized actions', async () => {
  expect(await requestEditorLeave(() => 3)).toBe(3)
  await expect(requestEditorLeave(() => { throw new Error('sync failure') })).rejects.toThrow('sync failure')
  await expect(requestEditorLeave(async () => { throw new Error('async failure') })).rejects.toThrow('async failure')
  let proceed!: () => void
  const stale = registerEditorLeaveGuard((_proceed, cancel) => cancel())
  expect(await requestEditorLeave(() => 4)).toBeUndefined()
  const remove = registerEditorLeaveGuard((next) => { proceed = next })
  stale()
  const pending = requestEditorLeave(() => requestEditorLeave(() => 5))
  proceed()
  expect(await pending).toBe(5)
  remove()
  expect(await requestEditorLeave(() => 6)).toBe(6)
})
