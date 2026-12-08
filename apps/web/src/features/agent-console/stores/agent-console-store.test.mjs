import assert from 'node:assert/strict'
import test from 'node:test'
import { MAX_DRAFT_ATTACHMENTS, SEED_SESSION_DEFAULT_TITLES, useAgentConsoleStore } from './agent-console-store.ts'

const key = 'muse.console.session-meta.v1'
const get = useAgentConsoleStore.getState
function reset() { useAgentConsoleStore.setState(useAgentConsoleStore.getInitialState(), true) }
function ref(i, more = {}) { return { id: `ref-${i}`, url: `/img/${i}`, name: `Image ${i}`, source: 'library', ...more } }

test('agent console preserves panel choices while clearing temporary actor drafts', (t) => {
  reset()
  t.after(reset)
  assert.deepEqual(get().sessionTitles, SEED_SESSION_DEFAULT_TITLES)
  get().toggleLeftSidebar()
  get().toggleRightPanel()
  assert.equal(get().leftSidebarOpen, false)
  assert.equal(get().rightPanelOpen, true)
  get().setLeftSidebarOpen(true)
  get().setRightPanelOpen(false)
  get().setRightPanelTab('tools')
  get().setActiveSessionId('work-1')
  get().consumeReuseQuery('?prompt=Captured+from+Library&kind=image')
  assert.equal(get().draftPrompt, 'Captured from Library')
  get().setDraftPrompt('User edited text')
  get().consumeReuseQuery('?prompt=Captured+from+Library&kind=image')
  assert.equal(get().draftPrompt, 'User edited text')
  get().addDraftAttachment(ref(0))
  get().resetForActor()
  assert.deepEqual([get().draftPrompt, get().activeSessionId, get().lastReuseQuery, get().draftAttachments], ['', null, '', []])
  assert.deepEqual([get().leftSidebarOpen, get().rightPanelOpen, get().rightPanelTab], [true, false, 'tools'])
})

test('draft attachments replace duplicates, protect their cap, and can be removed or cleared', (t) => {
  reset()
  t.after(reset)
  for (let i = 0; i < MAX_DRAFT_ATTACHMENTS; i += 1) assert.equal(get().addDraftAttachment(ref(i)), true)
  assert.equal(get().addDraftAttachment(ref(40)), false)
  assert.equal(get().addDraftAttachment(ref(0, { name: 'Renamed' })), true)
  assert.equal(get().draftAttachments[0].name, 'Renamed')
  assert.equal(get().addDraftAttachment(ref(40, { url: '/img/1' })), true)
  assert.equal(get().draftAttachments[1].id, 'ref-40')
  get().removeDraftAttachment('ref-40')
  assert.equal(get().draftAttachments.length, MAX_DRAFT_ATTACHMENTS - 1)
  get().clearDraftAttachments()
  assert.deepEqual(get().draftAttachments, [])
})

test('pinning, renaming, deleting and attachment recording are persisted to local storage', (t) => {
  reset()
  t.after(reset)
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'window')
  const writes = []
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { localStorage: {
    setItem(name, serialized) { writes.push([name, JSON.parse(serialized)]) },
  } } })
  t.after(() => previous ? Object.defineProperty(globalThis, 'window', previous) : delete globalThis.window)
  get().setActiveSessionId('s1')
  get().togglePinSession('s1')
  get().togglePinSession('s2')
  get().togglePinSession('s1')
  assert.deepEqual(get().pinnedSessionIds, ['s2'])
  get().togglePinSession('s1')
  get().recordMessageAttachments('s1', 'ignored', [])
  get().recordMessageAttachments('', 'ignored', [ref(0)])
  get().recordMessageAttachments('s1', '  prompt   ', [ref(0)])
  assert.deepEqual(get().messageAttachments, { 's1:prompt': [ref(0)] })
  get().ensureSessionTitle('s1', ' '.repeat(5))
  assert.equal(get().sessionTitles.s1, undefined)
  get().ensureSessionTitle('s1', ' a'.repeat(30))
  assert.equal(get().sessionTitles.s1.length, 36)
  get().ensureSessionTitle('s1', 'do not overwrite')
  assert.notEqual(get().sessionTitles.s1, 'do not overwrite')
  get().renameSession('s1', ' ')
  assert.equal(get().sessionTitles.s1.length, 36)
  get().renameSession('s1', ' ' + 'x'.repeat(70) + ' ')
  assert.equal(get().sessionTitles.s1, 'x'.repeat(60))
  get().deleteSession('s1')
  get().deleteSession('s1')
  assert.deepEqual(get().deletedSessionIds, ['s1'])
  assert.equal(get().activeSessionId, null)
  assert.deepEqual(get().pinnedSessionIds, ['s2'])
  get().setActiveSessionId('s2')
  get().clearSessions(['s2', 's3', 's3'])
  assert.equal(get().activeSessionId, null)
  get().setActiveSessionId('s4')
  get().clearSessions(['s3'])
  assert.equal(get().activeSessionId, 's4')
  assert.deepEqual(get().pinnedSessionIds, [])
  assert.deepEqual(writes.at(-1), [key, {
    deletedSessionIds: ['s1', 's2', 's3'], pinnedSessionIds: [],
    sessionTitles: { ...SEED_SESSION_DEFAULT_TITLES, s1: 'x'.repeat(60) },
    messageAttachments: { 's1:prompt': [ref(0)] },
  }])
  globalThis.window.localStorage.setItem = () => { throw new Error('storage is unavailable') }
  get().renameSession('s4', 'Works without persistence')
  assert.equal(get().sessionTitles.s4, 'Works without persistence')
})
