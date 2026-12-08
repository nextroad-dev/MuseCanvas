import assert from 'node:assert/strict'
import test from 'node:test'
import { appendMediaJobCompleted, assertAgentMediaApproval, linkAgentMediaJob, mediaCompletionDependencies, terminalAgentMediaTool, type AgentMediaSql } from './agent-media'
import { canonicalJsonDigest } from '../canonical-json-digest'

const scope = { ownerId: 'owner', sessionId: 'session', turnId: 'turn' }
function fixture(steps: Array<[RegExp, Record<string, unknown>[]]>) {
  const calls: { sql: string; params: unknown[] }[] = []
  const client: AgentMediaSql = { async query(sql, params = []) {
    calls.push({ sql, params })
    const step = steps.shift()
    assert.ok(step, `unexpected SQL: ${sql}`)
    assert.match(sql.replace(/\s+/g, ' '), step[0])
    const parameters = [...sql.matchAll(/\$(\d+)/g)].map(m => Number(m[1]))
    assert.equal(Math.max(0, ...parameters), params.length)
    return { rows: step[1], rowCount: step[1].length }
  } }
  return { client, calls, done() { assert.equal(steps.length, 0) } }
}

test('completion Outbox reads actual terminal timestamp/status on caller SQL, excludes retries, and uses exact cycle dedupe', async () => {
  const f = fixture([[/INSERT INTO outbox_events/, []]])
  await appendMediaJobCompleted(f.client, 'job')
  const { sql, params } = f.calls[0]
  assert.match(sql, /status IN \('succeeded','failed','canceled'\) AND completed_at IS NOT NULL/)
  assert.match(sql, /'completedAt',completed_at::text/)
  assert.match(sql, /'media.job.completed:' \|\| id \|\| ':' \|\| completed_at::text/)
  assert.match(sql, /ON CONFLICT\(dedupe_key\) WHERE dedupe_key IS NOT NULL DO NOTHING/)
  assert.deepEqual(params, ['job'])
  f.done()
})

test('approval enforcement validates durable tool arguments, approval and owned reserved estimate together', async () => {
  const args = { modelRevisionId: 'media-revision', prompt: 'draw' }
  const hash = canonicalJsonDigest(args)
  const f = fixture([
    [/c\.arguments_hash=\$5 AND c.status='executing' FOR UPDATE OF c/, [{ id: 'tool', arguments: args }]],
    [/JOIN agent_budget_reservations b .*a.status='approved'.*clock_timestamp\(\)<a.expires_at.*b.status='reserved'.*FOR UPDATE OF a,b/,
      [{ model_revision: 'language-revision', pricing_revision: 'price', reservation_id: 'reservation', amount: '0.000000000', currency: 'USD' }]],
  ])
  const binding = await assertAgentMediaApproval(f.client, scope, 'tool', 'round', hash)
  assert.equal(binding.modelRevision, 'language-revision')
  assert.equal(binding.reservationId, 'reservation')
  assert.match(f.calls[1].sql, /a.model_revision=t.config_snapshot->>'modelRevisionId'/)
  assert.match(f.calls[1].sql, /s.owner_id=\$5/)
  assert.deepEqual(f.calls[0].params, ['tool', 'turn', 'session', 'round', hash])
  f.done()
})

test('approval missing/rejected/expired or changed durable tool arguments refuses before any effect', async () => {
  const args = { prompt: 'draw' }, hash = canonicalJsonDigest(args)
  for (const approvedTool of [false, true]) {
    const steps: Array<[RegExp, Record<string, unknown>[]]> = [[/SELECT c.id,c.arguments/, [{ id: 'tool', arguments: approvedTool ? args : { prompt: 'different' } }]]]
    if (approvedTool) steps.push([/FROM agent_approvals/, []])
    const f = fixture(steps)
    await assert.rejects(assertAgentMediaApproval(f.client, scope, 'tool', 'round', hash), { code: 'APPROVAL_CONFLICT' })
    assert.ok(f.calls.every(c => c.sql.startsWith('SELECT')))
    f.done()
  }
})

test('link replay requires same job and owner/session/turn; a conflicting position refuses', async () => {
  for (const job of ['job', 'different']) {
    const f = fixture([[/INSERT INTO agent_tool_job_links/, []], [/SELECT media_job_id FROM agent_tool_job_links/, [{ media_job_id: job }]]])
    const effect = linkAgentMediaJob(f.client, scope, 'tool', 'job')
    if (job === 'job') await effect
    else await assert.rejects(effect, { code: 'IDEMPOTENCY_CONFLICT' })
    assert.deepEqual(f.calls[1].params, ['tool', 'session', 'turn', 'owner'])
    f.done()
  }
})

test('completion verifies Outbox/DB identity, owner link, current terminal status and exact retry cycle', async () => {
  const f = fixture([[/SELECT DISTINCT l.owner_id/, []]])
  assert.deepEqual(await mediaCompletionDependencies(f.client, 'event', 'job'), [])
  const sql = f.calls[0].sql
  assert.match(sql, /e.event_type='media.job.completed'/)
  assert.match(sql, /l.owner_id=j.created_by/)
  assert.match(sql, /e.payload->>'completedAt'=j.completed_at::text/)
  assert.match(sql, /e.payload->>'status'=j.status::text/)
  assert.match(sql, /e.payload->>'jobId'=j.id::text/)
  f.done()
})

test('media tool settlement waits for all jobs and committed output, then preserves terminal outcomes', async () => {
  const deps = { ...scope, toolCallId: 'tool' }
  const valid: Array<[RegExp, Record<string, unknown>[]]> = [
    [/FROM users.*FOR NO KEY UPDATE/, [{ id: scope.ownerId, status: 'active', deleted_at: null }]],
    [/FROM agent_sessions.*FOR UPDATE/, [{ active_turn_id: scope.turnId, archived_at: null }]],
    [/FROM agent_turns.*FOR UPDATE/, [{ status: 'waiting_tools', cancel_requested_at: null }]],
    [/FROM agent_tool_calls.*FOR UPDATE/, [{ status: 'waiting_external' }]],
  ]
  const jobsRead = /FROM agent_tool_job_links l JOIN generation_jobs.*FOR SHARE OF j/
  const assetRead = /FROM generation_outputs o JOIN assets/
  const job = { id: 'job', owner_id: scope.ownerId, created_by: scope.ownerId, completed_at: 'recent' }
  for (const [extra, expected] of [
    [{ ...job, status: 'running', completed_at: null }, 'ack'],
    [{ ...job, status: 'succeeded' }, 'wait'],
    [{ ...job, status: 'failed' }, 'final'],
    [{ ...job, status: 'canceled' }, 'final'],
    [{ ...job, status: 'failed', created_by: 'another-fixture-user' }, 'skip'],
  ] as const) {
    const steps: Array<[RegExp, Record<string, unknown>[]]> = [...valid, [jobsRead, [extra]]]
    if (expected === 'wait' || expected === 'final') steps.push([assetRead, []])
    const f = fixture(steps)
    const result = await terminalAgentMediaTool(f.client, deps)
    assert.equal(result.kind, expected)
    if (result.kind === 'final') {
      assert.equal(result.status, extra.status === 'failed' ? 'failed' : 'cancelled')
      assert.deepEqual(result.result.jobs, [{ jobId: job.id, status: extra.status, assetIds: [] }])
    }
    f.done()
  }
  const completed = fixture([...valid, [jobsRead, [{ ...job, status: 'succeeded' }]], [assetRead, [{ id: 'preview' }]]])
  assert.deepEqual(await terminalAgentMediaTool(completed.client, deps), {
    kind: 'final', status: 'completed', result: { content: 'Media generation completed: job',
      jobs: [{ jobId: job.id, status: 'succeeded', assetIds: ['preview'] }] },
  })
  assert.deepEqual(completed.calls.at(-1)?.params, ['job', scope.ownerId])
  completed.done()

  for (const [status, expected] of [['recorded', 'wait'], ['completed', 'skip']] as const) {
    const f = fixture([...valid.slice(0, 3), [/FROM agent_tool_calls.*FOR UPDATE/, [{ status }]]])
    assert.deepEqual(await terminalAgentMediaTool(f.client, deps), { kind: expected })
    f.done()
  }
})
