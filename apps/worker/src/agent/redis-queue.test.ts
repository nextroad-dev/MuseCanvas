import assert from 'node:assert/strict'
import test from 'node:test'
import { AGENT_CONSUMER_GROUP, AGENT_MEDIA_CONSUMER_GROUP, createAgentRedisQueue } from './redis-queue'
import { AGENT_MEDIA_EVENT_STREAM, AGENT_STREAM } from '../queue/outbox-routing'
import { CONSUMER_BLOCK_MS, consumer, createBlockingRedis, HEARTBEAT_TTL_MS, redis, STALE_PENDING_IDLE_MS } from '../shared/infra'

/** Locate methods on actual node-redis prototypes without relying on their depth. */
function memberOwner<T extends object, K extends Extract<keyof T, string>>(target: T, key: K): Pick<T, K> {
  for (let owner: object | null = target; owner; owner = Object.getPrototypeOf(owner)) {
    if (Object.hasOwn(owner, key)) return owner as Pick<T, K>
  }
  throw new Error('node-redis method unavailable: ' + key)
}

test('agent Redis adapter isolates stream IO and preserves cursor, heartbeat and acknowledgement semantics', async t => {
  const prototypeSample = createBlockingRedis()
  const open = new Set<object>()
  const connect = t.mock.method(memberOwner(prototypeSample, 'connect'), 'connect', async function (this: object) {
    open.add(this)
    return this
  })
  t.mock.getter(memberOwner(prototypeSample, 'isOpen'), 'isOpen', function (this: object) { return open.has(this) })
  const destroy = t.mock.method(memberOwner(prototypeSample, 'destroy'), 'destroy', function (this: object) { open.delete(this) })
  const message = { id: '1-0', message: { eventId: 'event' } }
  let response: Array<{ messages: typeof message[] }> | null = [{ messages: [message] }]
  const read = t.mock.method(memberOwner(prototypeSample, 'xReadGroup'), 'xReadGroup', async () => response)
  let createGroupError: Error | null = null
  const createGroup = t.mock.method(redis, 'xGroupCreate', async () => {
    if (createGroupError) throw createGroupError
    return 'OK'
  })
  const reclaim = t.mock.method(redis, 'xAutoClaim', async () => ({ nextId: '2-0', messages: [null, message] }))
  const set = t.mock.method(redis, 'set', async () => 'OK')
  const exists = t.mock.method(redis, 'exists', async (key: string) => key.endsWith(':1-0') ? 1 : 0)
  const ack = t.mock.method(redis, 'xAck', async () => 1)
  const turns = createAgentRedisQueue('turn')
  const media = createAgentRedisQueue('media')
  t.after(() => { turns.close(); media.close() })
  await turns.initialize()
  createGroupError = new Error('BUSYGROUP Consumer Group name already exists')
  await turns.initialize()
  await media.initialize()
  assert.equal(connect.mock.callCount(), 2)
  assert.notEqual(connect.mock.calls[0].this, connect.mock.calls[1].this)
  assert.deepEqual(createGroup.mock.calls.map(call => call.arguments), [
    [AGENT_STREAM, AGENT_CONSUMER_GROUP, '0', { MKSTREAM: true }],
    [AGENT_STREAM, AGENT_CONSUMER_GROUP, '0', { MKSTREAM: true }],
    [AGENT_MEDIA_EVENT_STREAM, AGENT_MEDIA_CONSUMER_GROUP, '0', { MKSTREAM: true }],
  ])

  assert.deepEqual(await turns.read(2), [message])
  response = null
  assert.deepEqual(await media.read(3, false), [])
  assert.deepEqual(read.mock.calls.map(call => call.arguments), [
    [AGENT_CONSUMER_GROUP, consumer, { key: AGENT_STREAM, id: '>' }, { COUNT: 2, BLOCK: CONSUMER_BLOCK_MS }],
    [AGENT_MEDIA_CONSUMER_GROUP, consumer, { key: AGENT_MEDIA_EVENT_STREAM, id: '>' }, { COUNT: 3 }],
  ])
  assert.deepEqual(await turns.reclaim('1-0', 5), { cursor: '2-0', messages: [message] })
  assert.deepEqual(reclaim.mock.calls[0].arguments, [AGENT_STREAM, AGENT_CONSUMER_GROUP, consumer, STALE_PENDING_IDLE_MS, '1-0', { COUNT: 5 }])
  await turns.heartbeat('1-0')
  assert.deepEqual(set.mock.calls[0].arguments, ['hb:' + AGENT_CONSUMER_GROUP + ':1-0', '1', { expiration: { type: 'PX', value: HEARTBEAT_TTL_MS } }])
  assert.equal(await turns.heartbeatExists('1-0'), true)
  assert.equal(await turns.heartbeatExists('2-0'), false)
  assert.equal(exists.mock.callCount(), 2)
  await media.ack('1-0')
  assert.deepEqual(ack.mock.calls[0].arguments, [AGENT_MEDIA_EVENT_STREAM, AGENT_MEDIA_CONSUMER_GROUP, '1-0'])

  createGroupError = new Error('connection unavailable')
  await assert.rejects(media.initialize(), error => error === createGroupError)
  turns.close()
  turns.close()
  media.close()
  assert.equal(destroy.mock.callCount(), 2)
})
