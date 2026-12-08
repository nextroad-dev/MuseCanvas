import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { test } from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { useAgentConsole } from './useAgentConsole.ts'
import { queryKeys } from './query-keys.ts'
import { ApiError } from '../services/api.ts'
import { clientApi } from '../services/client-api.ts'

const { QueryClient, QueryClientProvider } = createRequire(import.meta.url)('@tanstack/react-query')

const session = { id: 's1', ownerId: 'actor', inputRevision: '1' }
const running = { id: 't1', sessionId: session.id, revision: '1', status: 'running' }
const pending = { id: 'p1', sessionId: session.id, revision: '1', status: 'pending' }
const accepted = { turn: { ...running, revision: '2' }, acceptedInputRevision: '2' }
const snapshot = (more = {}) => ({
  session, activeTurn: running, items: [{ id: 'i2', sessionId: session.id, sequence: '5' }],
  eventCursor: '9', lastItemSequence: '5', itemsHasMore: true, nextItemsCursor: '5',
  tools: [{ id: 'tool1', revision: '1' }], approvals: [pending], summariesTruncated: false, ...more,
})
function harness(t, { actor = 'actor', mode = 'live', id = session.id, initial, pages } = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  t.after(() => client.clear())
  if (mode === 'live' && actor) client.setQueryData(queryKeys.session, { user: { id: actor } })
  const actorId = mode === 'mock' ? 'mock-preview' : actor
  if (initial) client.setQueryData(queryKeys.agent.snapshot(actorId, id), initial)
  if (pages) client.setQueryData(queryKeys.agent.sessions(actorId), { pages, pageParams: [undefined] })
  function controller() {
    let result
    function Probe() { result = useAgentConsole(id, { mode }); return null }
    renderToStaticMarkup(createElement(QueryClientProvider, { client }, createElement(Probe)))
    return result
  }
  return { client, controller, actorId }
}

test('agent controller only restores the matching actor and session snapshot', (t) => {
  const { client, controller, actorId } = harness(t, { initial: snapshot(), pages: [{ sessions: [session], nextCursor: 'page-2' }] })
  const state = controller()
  assert.equal(state.actorId, 'actor')
  assert.equal(state.serviceStatus, 'ready')
  assert.deepEqual(state.sessions, [session])
  assert.equal(state.hasMoreSessions, true)
  assert.equal(state.hasOlderItems, true)
  assert.equal(state.session.id, session.id)
  assert.equal(state.turnActive, true)
  assert.deepEqual(state.pendingApprovals, [pending])
  assert.equal(state.tools[0].id, 'tool1')
  assert.equal(state.timeline.eventCursor, '9')
  client.setQueryData(queryKeys.agent.snapshot(actorId, session.id), snapshot({ session: { ...session, id: 'wrong' } }))
  assert.equal(controller().session, null)
})

test('signed-out live console disables agent queries; mock mode does not fetch authentication', (t) => {
  const live = harness(t, { actor: '', id: null })
  const controller = live.controller()
  assert.equal(controller.actorId, '')
  assert.equal(controller.connectionState, 'idle')
  assert.equal(live.client.getQueryCache().find({ queryKey: queryKeys.agent.sessions('') }).options.enabled, false)
  assert.equal(live.client.getQueryCache().find({ queryKey: queryKeys.agent.snapshot('', '') }).options.enabled, false)
  const preview = harness(t, { mode: 'mock', initial: snapshot() })
  assert.equal(preview.controller().actorId, 'mock-preview')
  assert.equal(preview.client.getQueryCache().find({ queryKey: queryKeys.session }).options.enabled, false)
  assert.equal(preview.client.getQueryCache().find({ queryKey: queryKeys.agent.sessions('mock-preview') }).options.enabled, true)
})

test('query pagination forwards the server cursor and terminal errors do not retry', async (t) => {
  const list = t.mock.method(clientApi.agent, 'listSessions', async ({ cursor }) =>
    cursor ? { sessions: [{ id: 's2' }], nextCursor: null } : { sessions: [session], nextCursor: 'page-2' },
  )
  const getSnapshot = t.mock.method(clientApi.agent, 'getSnapshot', async () => snapshot())
  const { client, actorId, controller } = harness(t)
  let view = controller()
  const key = queryKeys.agent.sessions(actorId)
  const query = client.getQueryCache().find({ queryKey: key })
  const snapshotQuery = client.getQueryCache().find({ queryKey: queryKeys.agent.snapshot(actorId, session.id) })
  assert.equal(query.options.retry(0, new ApiError(404, 'NOT_FOUND', 'closed')), false)
  assert.equal(query.options.retry(0, Error('transient')), true)
  assert.equal(query.options.retry(1, Error('transient')), false)
  await query.fetch()
  view = controller()
  await view.sessionsQuery.fetchNextPage()
  assert.deepEqual(controller().sessions.map((row) => row.id), ['s1', 's2'])
  assert.deepEqual(list.mock.calls.map((call) => call.arguments), [[{ limit: 30 }], [{ limit: 30, cursor: 'page-2' }]])
  assert.deepEqual(await snapshotQuery.fetch(), snapshot())
  assert.deepEqual(getSnapshot.mock.calls[0].arguments, [session.id, { limit: 50 }])
})

test('service status distinguishes disabled, admission-closed, and network errors', async (t) => {
  const { client, actorId, controller } = harness(t, { pages: [{ sessions: [session], nextCursor: null }] })
  controller()
  const query = client.getQueryCache().find({ queryKey: queryKeys.agent.sessions(actorId) })
  for (const [error, status] of [
    [new ApiError(404, 'NOT_FOUND', 'disabled'), 'disabled_404'],
    [new ApiError(503, 'UNAVAILABLE', 'maintenance'), 'admission_closed_503'],
    [new Error('connection lost'), 'error'],
  ]) {
    await assert.rejects(query.fetch({ ...query.options, retry: false, queryFn: async () => { throw error } }), { message: error.message })
    assert.equal(controller().serviceStatus, status)
    assert.equal(controller().error, error)
  }
})

test('create/send/steer/cancel/approve mutations forward scoped identifiers and seed created cache', async (t) => {
  const created = { ...session, id: 'new-session' }
  const approved = { ...pending, status: 'approved', revision: '2' }
  const cancelled = { ...running, status: 'cancelled', revision: '3' }
  const services = [
    ['createSession', created], ['sendMessage', accepted], ['steerTurn', accepted],
    ['cancelTurn', cancelled], ['resolveApproval', approved],
  ]
  const mocks = Object.fromEntries(services.map(([name, result]) => [name, t.mock.method(clientApi.agent, name, async () => result)]))
  const { client, actorId, controller } = harness(t, { initial: snapshot(), pages: [{ sessions: [session], nextCursor: null }] })
  const state = controller()
  await state.createSession({ agentDefinitionId: 'def', definitionVersion: 2 })
  const [request] = mocks.createSession.mock.calls[0].arguments
  assert.match(request.clientRequestId, /^[0-9a-f-]{36}$/i)
  assert.equal(request.agentDefinitionId, 'def')
  assert.equal(request.definitionVersion, 2)
  assert.deepEqual(client.getQueryData(queryKeys.agent.snapshot(actorId, created.id)).session, created)
  assert.equal(client.getQueryState(queryKeys.agent.sessions(actorId)).isInvalidated, true)
  const attachments = [{ kind: 'asset', assetId: 'asset' }]
  assert.equal(await state.sendMessage({ content: 'Draw', clientMessageId: 'message', attachments }), accepted)
  assert.deepEqual(mocks.sendMessage.mock.calls[0].arguments, [session.id, { content: 'Draw', clientMessageId: 'message', attachments }])
  await state.sendMessage({ sessionId: 'different', content: 'Other session', attachments: [] })
  const [target, payload] = mocks.sendMessage.mock.calls[1].arguments
  assert.equal(target, 'different')
  assert.match(payload.clientMessageId, /^[0-9a-f-]{36}$/i)
  assert.equal(Object.hasOwn(payload, 'attachments'), false)
  assert.equal(await state.steerTurn({ turnId: running.id, content: 'Darker', clientMessageId: 'steer', attachments }), accepted)
  assert.deepEqual(mocks.steerTurn.mock.calls[0].arguments, [running.id, { content: 'Darker', clientMessageId: 'steer', attachments }])
  assert.equal(await state.cancelTurn(), cancelled)
  assert.deepEqual(mocks.cancelTurn.mock.calls[0].arguments, [running.id])
  assert.equal(await state.resolveApproval({ approvalId: pending.id, decision: 'approve', expectedArgumentsHash: 'snapshot-hash' }), approved)
  assert.deepEqual(mocks.resolveApproval.mock.calls[0].arguments, [pending.id, { decision: 'approve', expectedArgumentsHash: 'snapshot-hash' }])
})

test('history fetch deduplicates in-flight requests and resync drains every cursor', async (t) => {
  const { client, actorId, controller } = harness(t, { initial: snapshot() })
  const state = controller()
  let release
  const list = t.mock.method(clientApi.agent, 'listItems', async (_sessionId, { cursor }) => {
    if (cursor === '5') return await new Promise((resolve) => { release = resolve })
    return { items: [{ id: 'i1', sessionId: session.id, sequence: '2' }], nextCursor: '0', hasMore: false }
  })
  const first = state.loadOlderItems()
  await state.loadOlderItems()
  assert.equal(list.mock.callCount(), 1)
  release({ items: [], nextCursor: '3', hasMore: true })
  await first
  const getSnapshot = t.mock.method(clientApi.agent, 'getSnapshot', async () => snapshot({ nextItemsCursor: '3' }))
  await state.resync()
  assert.equal(getSnapshot.mock.callCount(), 1)
  assert.deepEqual(list.mock.calls.map((call) => call.arguments), [
    [session.id, { cursor: '5', limit: 50 }], [session.id, { cursor: '3', limit: 50 }],
  ])
  assert.equal(client.getQueryData(queryKeys.agent.snapshot(actorId, session.id)).nextItemsCursor, '3')
})

test('agent actions refuse missing session or turn before making requests', async (t) => {
  const { controller } = harness(t, { id: null })
  const send = t.mock.method(clientApi.agent, 'sendMessage', async () => assert.fail('unexpected request'))
  const cancel = t.mock.method(clientApi.agent, 'cancelTurn', async () => assert.fail('unexpected request'))
  const status = controller()
  await assert.rejects(status.sendMessage({ content: 'Without session' }), /请先选择或创建/)
  await assert.rejects(status.cancelTurn(), /没有进行中的轮次/)
  await status.loadOlderItems()
  await status.resync()
  assert.equal(send.mock.callCount(), 0)
  assert.equal(cancel.mock.callCount(), 0)
})
