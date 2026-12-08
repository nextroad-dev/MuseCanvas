import assert from 'node:assert/strict'
import { test } from 'node:test'
import { useAuthUiStore } from './auth-ui-store.ts'
import { useLibraryUiStore } from './library-ui-store.ts'

test('login form holds only transient input and resets invitations and email after the flow', (t) => {
  const get = useAuthUiStore.getState
  t.after(() => get().reset())
  assert.equal(get().step, 'email')
  get().setEmail('demo@example.invalid')
  get().setRequiresInvitation(true)
  get().setStep('code')
  assert.equal(get().step, 'code')
  assert.equal(get().email, 'demo@example.invalid')
  assert.equal(get().requiresInvitation, true)
  get().reset()
  assert.equal(get().step, 'email')
  assert.equal(get().email, '')
  assert.equal(get().requiresInvitation, false)
})

test('library tab changes clear stale selection while preserving query and grid density', (t) => {
  const get = useLibraryUiStore.getState
  t.after(() => useLibraryUiStore.setState(useLibraryUiStore.getInitialState(), true))
  assert.equal(get().columns, 3)
  get().setColumns(6)
  get().setQuery('fog')
  get().toggleSelect('one')
  assert.deepEqual(get().selectedIds, ['one'])
  get().toggleSelect('one')
  assert.deepEqual(get().selectedIds, [])
  get().selectMany(['one', 'two', 'one'])
  assert.deepEqual(get().selectedIds, ['one', 'two'])
  get().setTab('video')
  assert.deepEqual(get().filters, { tab: 'video', q: 'fog' })
  assert.equal(get().columns, 6)
  assert.deepEqual(get().selectedIds, [])
  get().toggleSelect('next')
  get().clearSelection()
  assert.deepEqual(get().selectedIds, [])
})
