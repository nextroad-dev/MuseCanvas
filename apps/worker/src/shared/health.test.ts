import assert from 'node:assert/strict'
import { once } from 'node:events'
import { Server } from 'node:http'
import test from 'node:test'
import { createWorkerHealth, startHealthServer } from './health'

test('worker readiness requires queue and scheduler progress and expires independently', () => {
  let now = 0
  const health = createWorkerHealth(() => now)
  assert.equal(health.ready(), false)
  health.queueProgress()
  assert.equal(health.ready(), false)
  health.scheduleProgress()
  assert.equal(health.ready(), true)
  now = 60_000
  assert.equal(health.ready(), false, 'a stalled scheduler fails readiness even with a live queue')
  health.scheduleProgress()
  assert.equal(health.ready(), true)
  now = 120_000
  health.scheduleProgress()
  assert.equal(health.ready(), false, 'a stalled consumer fails readiness even with a live scheduler')
  health.queueProgress()
  assert.equal(health.ready(), true)
})

test('stream metrics can be scraped independently of worker readiness without exposing payloads', () => {
  assert.equal(createWorkerHealth().metrics(), null)
  const health = createWorkerHealth(() => 0, () => 'agent_stream_trim_deleted_total{kind="turn"} 3\n')
  assert.equal(health.ready(), false)
  assert.equal(health.metrics(), 'agent_stream_trim_deleted_total{kind="turn"} 3\n')
})

test('health HTTP routes keep metrics available while readiness still returns unavailable', async t => {
  const originalPort = process.env.WORKER_HEALTH_PORT
  process.env.WORKER_HEALTH_PORT = '3010'
  t.after(() => {
    if (originalPort === undefined) delete process.env.WORKER_HEALTH_PORT
    else process.env.WORKER_HEALTH_PORT = originalPort
  })
  const originalListen = Server.prototype.listen
  const listen = t.mock.method(Server.prototype, 'listen', function (this: Server, port: number, hostname: string) {
    assert.equal(port, 3010)
    assert.equal(hostname, '127.0.0.1')
    // Use an ephemeral local port so other concurrent tests cannot collide.
    return Reflect.apply(originalListen, this, [0, hostname])
  })
  const metrics = 'agent_stream_trim_deleted_total{kind="turn"} 3\n'
  const health = createWorkerHealth(() => 0, () => metrics)
  const server = startHealthServer(health)
  listen.mock.restore()
  t.after(() => new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve())))
  await once(server, 'listening')
  const address = server.address()
  assert.ok(address && typeof address !== 'string')
  const read = (path: string) => fetch(`http://127.0.0.1:${address.port}${path}`)

  const unavailable = await read('/health')
  assert.equal(unavailable.status, 503)
  assert.deepEqual(await unavailable.json(), { status: 'unavailable' })
  const scrape = await read('/metrics')
  assert.equal(scrape.status, 200)
  assert.equal(scrape.headers.get('content-type'), 'text/plain; version=0.0.4; charset=utf-8')
  assert.equal(await scrape.text(), metrics)
  const unknown = await read('/unknown')
  assert.equal(unknown.status, 404)
  await unknown.text()

  health.queueProgress()
  health.scheduleProgress()
  const ready = await read('/health')
  assert.equal(ready.status, 200)
  assert.deepEqual(await ready.json(), { status: 'ready' })
})

test('health server rejects invalid ports before starting a listener', t => {
  const originalPort = process.env.WORKER_HEALTH_PORT
  t.after(() => {
    if (originalPort === undefined) delete process.env.WORKER_HEALTH_PORT
    else process.env.WORKER_HEALTH_PORT = originalPort
  })
  for (const invalid of ['unsafe', '22', '65536', '1024.5']) {
    process.env.WORKER_HEALTH_PORT = invalid
    assert.throws(() => startHealthServer(createWorkerHealth()), /INVALID_WORKER_HEALTH_PORT/)
  }
})
