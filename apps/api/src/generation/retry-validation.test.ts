import assert from 'node:assert/strict'
import test from 'node:test'
import type { PoolClient } from 'pg'
import { validateRetryRequest } from './retry-validation'

const job = { id: 'existing-job', modelId: 'pinned-model', revisionId: 'old-revision' }
const caps = {
  modes: ['text_to_image'],
  parameters: [{ name: 'count', type: 'integer', min: 1, max: 4 }],
  inputSlots: [],
  maxCount: 4,
}
const model = { model_kind: 'image', capabilities: caps, defaults: { count: 2 } }

function client(row?: object, fail = false) {
  const queries: Array<{ sql: string; args: unknown[] }> = []
  const ports = {
    async query(sql: string, args: unknown[]) {
      queries.push({ sql, args })
      if (fail) throw new Error('fixture database read error')
      return { rows: row ? [row] : [] }
    },
  }
  return { pool: ports as unknown as PoolClient, queries }
}

test('retry consults the pinned revision and accepts its valid normalized request', async () => {
  const { pool, queries } = client(model)
  assert.deepEqual(await validateRetryRequest(pool, { ...job, normalizedRequest: '{"prompt":"a lake","parameters":{"count":3},"inputs":[]}' }), { ok: true })
  assert.equal(queries.length, 1)
  assert.deepEqual(queries[0].args, [job.modelId, job.revisionId])
  assert.match(queries[0].sql, /COALESCE\(pinned\.capabilities, rev\.capabilities\)/)
  assert.match(queries[0].sql, /m\.enabled=true/)
  assert.deepEqual(await validateRetryRequest(pool, { ...job, revisionId: null, normalizedRequest: { prompt: 'a lake' } }), { ok: true })
  assert.deepEqual(queries[1].args, [job.modelId, null])
})

test('retry fails closed when the model or usable contract disappears', async () => {
  for (const port of [client(), client(undefined, true)]) {
    const failure = await validateRetryRequest(port.pool, { ...job, normalizedRequest: [] })
    assert.ok(!failure.ok)
    assert.deepEqual([failure.code, failure.status], ['MODEL_NOT_AVAILABLE', 409])
  }
  for (const capabilities of [null, 'broken', { ...caps, declaredBy: 'undeclared' }]) {
    const failure = await validateRetryRequest(client({ ...model, capabilities }).pool, { ...job, normalizedRequest: 'broken' })
    assert.ok(!failure.ok)
    assert.deepEqual([failure.code, failure.status], ['MODEL_CAPABILITIES_UNDECLARED', 409])
  }
})

test('retry rejects out-of-contract parameters and unusable legacy prompts', async () => {
  const { pool } = client(model)
  const invalidCount = await validateRetryRequest(pool, { ...job, normalizedRequest: { prompt: 'a lake', parameters: { count: 5 } } })
  assert.ok(!invalidCount.ok)
  assert.equal(invalidCount.status, 400)
  assert.ok(invalidCount.details)
  for (const value of ['null', '[1]', '{oops', null, 5, { prompt: 3, inputs: {} }]) {
    const failure = await validateRetryRequest(pool, { ...job, normalizedRequest: value })
    assert.ok(!failure.ok)
    assert.deepEqual([failure.code, failure.status], ['EMPTY_PROMPT', 400])
  }
})
