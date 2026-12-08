import assert from 'node:assert/strict'
import { once } from 'node:events'
import { createServer } from 'node:http'
import test from 'node:test'
import { initializeObservability, normalizeOtlpTraceEndpoint, shutdownObservability, withSpan } from './index'

test('disabled endpoint returns false without starting telemetry', async () => {
  const previous = process.env.OTEL_EXPORTER_OTLP_ENDPOINT
  delete process.env.OTEL_EXPORTER_OTLP_ENDPOINT
  try {
    assert.equal(await initializeObservability('test-service'), false)
  } finally {
    if (previous !== undefined) process.env.OTEL_EXPORTER_OTLP_ENDPOINT = previous
  }
})

test('normalizes base endpoint and preserves explicit traces endpoint', () => {
  assert.equal(normalizeOtlpTraceEndpoint('https://collector.example/otel'), 'https://collector.example/otel/v1/traces')
  assert.equal(normalizeOtlpTraceEndpoint('http://localhost:4318/v1/traces'), 'http://localhost:4318/v1/traces')
})

test('rejects unsafe or unsupported endpoints', () => {
  for (const endpoint of [
    'ftp://collector.example',
    'https://user:secret@collector.example',
    'https://collector.example?token=secret',
    'https://collector.example/#fragment',
    'not a url',
  ]) assert.equal(normalizeOtlpTraceEndpoint(endpoint), undefined)
})

test('runs callback transparently when telemetry is disabled', async () => {
  const expected = { value: 42 }
  assert.equal(await withSpan('operation', { safe: true }, async () => expected), expected)
})

test('shutdown is a no-op when telemetry is disabled', async () => {
  await shutdownObservability()
})

test('an invalid collector warns without disclosing its URL', async t => {
  const warning = t.mock.method(console, 'warn', () => {})
  assert.equal(await initializeObservability('test-service', 'http://fixture-secret@127.0.0.1'), false)
  assert.equal(warning.mock.calls.length, 1)
  assert.match(String(warning.mock.calls[0]?.arguments[0]), /continuing without telemetry/)
  assert.doesNotMatch(String(warning.mock.calls[0]?.arguments[0]), /fixture-secret/)
})

test('parallel initialization starts one exporter and shutdown flushes spans to the configured collector', async t => {
  const collected: Array<{ url: string | undefined; method: string | undefined; body: Buffer }> = []
  const collector = createServer((request, response) => {
    const chunks: Buffer[] = []
    request.on('data', (chunk: Buffer) => chunks.push(chunk))
    request.once('end', () => {
      collected.push({ url: request.url, method: request.method, body: Buffer.concat(chunks) })
      response.writeHead(200, { 'content-type': 'application/json' }).end('{}')
    })
  })
  t.after(async () => {
    await shutdownObservability()
    if (collector.listening) await new Promise<void>((resolve, reject) => collector.close(error => error ? reject(error) : resolve()))
  })
  collector.listen(0, '127.0.0.1')
  await once(collector, 'listening')
  const address = collector.address()
  assert.ok(address && typeof address === 'object')
  const endpoint = `http://127.0.0.1:${address.port}/otel/`
  assert.deepEqual(await Promise.all([
    initializeObservability('coverage-fixture', endpoint),
    initializeObservability('coverage-fixture', endpoint),
  ]), [true, true])
  assert.equal(await initializeObservability('coverage-fixture', endpoint), true)
  assert.equal(await withSpan('fixture-work', { handled: true, size: 3 }, async () => 3), 3)
  const expected = new RangeError('fixture failure')
  await assert.rejects(withSpan('fixture-error', {}, async () => { throw expected }), (error: unknown) => error === expected)
  await shutdownObservability()
  assert.equal(collected.length, 1)
  assert.deepEqual(collected.map(item => [item.method, item.url]), [['POST', '/otel/v1/traces']])
  assert.ok(collected[0]?.body.includes('fixture-work'))
  assert.ok(collected[0]?.body.includes('fixture-error'))
  assert.ok(collected[0]?.body.includes('RangeError'))
})
