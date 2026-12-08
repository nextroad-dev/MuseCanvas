import assert from 'node:assert/strict'
import test from 'node:test'
import type { JsonObject } from '@musecanvas/contracts'
import { agentCoreDecimal, type AgentCoreClient } from './agent-core'
import { agentRoundCheckpoint, createAgentRoundRepository } from './agent-rounds'

const scope = { ownerId: 'actor', sessionId: 'session', turnId: 'turn' }
const call = { id: 'provider-1', name: 'render__v1', arguments: { prompt: 'mist', count: 1 } }
const blocks: JsonObject[] = [{ type: 'text', text: 'Ready to ' }, { type: 'tool_call', toolCall: call }, { type: 'text', text: 'render' }]
const checkpoint = {
  text: 'Ready to render',
  toolCalls: [call],
  contentBlocks: blocks,
}
function clientFor(steps: Array<{ query: RegExp; binds: unknown[]; rows?: object[]; rowCount?: number }>) {
  let cursor = 0
  const client = {
    query: async (sql: string, args: unknown[]) => {
      const step = steps[cursor++]
      assert.ok(step, 'unexpected query ' + sql)
      assert.match(sql, step.query)
      assert.deepEqual(args, step.binds)
      return { rows: step.rows ?? [], rowCount: step.rowCount ?? 0 }
    },
  } as unknown as AgentCoreClient
  return { client, done: () => assert.equal(cursor, steps.length) }
}

test('round checkpoints retain ordered messages and reject inconsistent projections or oversize work', () => {
  assert.deepEqual(agentRoundCheckpoint(checkpoint), checkpoint)
  assert.deepEqual(agentRoundCheckpoint({ text: 'ok', toolCalls: [] }), { text: 'ok', toolCalls: [] })
  for (const candidate of [
    null, [], { text: 42, toolCalls: [] },
    { ...checkpoint, toolCalls: [null] }, { ...checkpoint, toolCalls: [call, call] },
    { ...checkpoint, toolCalls: [{ ...call, arguments: ['not an object'] }] },
    { ...checkpoint, contentBlocks: 'not an array' },
    { ...checkpoint, contentBlocks: [{ type: 'unknown' }] },
    { ...checkpoint, contentBlocks: [{ type: 'text', text: 17 }] },
    { ...checkpoint, text: 'mismatch' },
    { ...checkpoint, toolCalls: [{ ...call, arguments: { prompt: 'different' } }] },
    { text: '', toolCalls: Array.from({ length: 33 }, (_, i) => ({ ...call, id: `call-${i}` })) },
    { text: 'x'.repeat(1_000_000), toolCalls: [] },
  ]) {
    assert.throws(() => agentRoundCheckpoint(candidate), /INVALID_ROUND_CHECKPOINT/)
  }
})

test('model rounds and tools preserve session scope, positions, revision and status compare-and-set', async () => {
  const round = createAgentRoundRepository()
  const input = { scope, position: 2, requestDigest: 'digest', inputRevision: agentCoreDecimal('5'), modelReferenceId: 'model' }
  const insertRound = /INSERT INTO agent_model_rounds.*RETURNING id,position,input_revision::text/
  const args = ['session', 'turn', 2, 'digest', '5', 'model']
  const complete = /UPDATE agent_model_rounds.*WHERE id=\$3 AND session_id=\$1 AND turn_id=\$2 AND status IN \('running','recorded'\)/
  const insertTool = /INSERT INTO agent_tool_calls.*RETURNING id,position/
  const transition = /UPDATE agent_tool_calls.*WHERE id=\$3 AND session_id=\$1 AND turn_id=\$2 AND status = ANY\(\$7::text\[\]\)/
  const f = clientFor([
    { query: insertRound, binds: args, rows: [] },
    { query: insertRound, binds: args, rows: [{ id: 'round', position: 2, input_revision: '5' }] },
    { query: complete, binds: ['session', 'turn', 'round', 'completed', '{"tokens":1}', JSON.stringify(checkpoint)], rowCount: 1 },
    { query: complete, binds: ['session', 'turn', 'round', 'failed', null, null] },
    { query: insertTool, binds: ['session', 'turn', 'round', 0, call.id, 'render', 1, JSON.stringify(call.arguments), 'hash', 'idempotency'],
      rows: [{ id: 'tool', position: 0 }] },
    { query: transition, binds: ['session', 'turn', 'tool', 'completed', '{"status":"ready"}', null, ['executing']], rowCount: 1 },
    { query: transition, binds: ['session', 'turn', 'tool', 'failed', null, '{"reason":"timeout"}', ['executing']] },
  ])
  await assert.rejects(round.beginModelRound(f.client, { ...input, position: 0 }), /INVALID_ROUND_POSITION/)
  await assert.rejects(round.beginModelRound(f.client, input), /AGENT_ROUND_NOT_FOUND/)
  assert.deepEqual(await round.beginModelRound(f.client, input), { roundId: 'round', position: 2, inputRevision: '5' })
  await round.completeModelRound(f.client, { scope, roundId: 'round', status: 'completed', usage: { tokens: 1 }, checkpoint })
  await assert.rejects(round.completeModelRound(f.client, { scope, roundId: 'round', status: 'failed', usage: null, checkpoint: null }), /AGENT_ROUND_NOT_RUNNING/)
  assert.deepEqual(await round.recordToolCalls(f.client, {
    scope, roundId: 'round', calls: [
      { providerCallId: call.id, toolName: 'render', toolSchemaVersion: 1, arguments: call.arguments, argumentsHash: 'hash', idempotencyKey: 'idempotency' },
    ],
  }), [{ toolCallId: 'tool', position: 0 }])
  const tool = { scope, toolCallId: 'tool', from: ['executing'] } as const
  assert.equal(await round.markToolCallStatus(f.client, { ...tool, to: 'completed', result: { status: 'ready' } }), true)
  assert.equal(await round.markToolCallStatus(f.client, { ...tool, to: 'failed', error: { reason: 'timeout' } }), false)
  f.done()
})
