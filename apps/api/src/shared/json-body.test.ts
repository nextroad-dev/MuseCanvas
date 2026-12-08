import assert from 'node:assert/strict'
import test from 'node:test'
import { readJsonBody } from './json-body'

function request(body: BodyInit, init: RequestInit = {}) {
  const options: RequestInit & { duplex: 'half' } = { ...init, method: 'POST', body, duplex: 'half' }
  return new Request('https://api.example.test', options)
}

test('reads UTF-8 across chunks at the exact byte limit', async () => {
  const bytes = new TextEncoder().encode('{"text":"中"}')
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(bytes.subarray(0, 10))
      controller.enqueue(bytes.subarray(10))
      controller.close()
    },
  })
  assert.deepEqual(await readJsonBody(request(stream), bytes.length, 1000), { text: '中' })
})

test('a stream over the byte cap rejects without waiting for transport cleanup', { timeout: 1000 }, async () => {
  let cancelled = false
  const stream = new ReadableStream<Uint8Array>({
    start(controller) { controller.enqueue(new Uint8Array(11)) },
    cancel() { cancelled = true; return new Promise<void>(() => {}) },
  })
  await assert.rejects(readJsonBody(request(stream), 10, 1000), { code: 'too_large' })
  assert.equal(cancelled, true)
  assert.equal(stream.locked, false)
})

test('deadline and disconnect cancel a pending read without parsing partial data', { timeout: 1000 }, async () => {
  for (const abort of [false, true]) {
    const controller = new AbortController()
    let cancelled = false
    const stream = new ReadableStream<Uint8Array>({ cancel() { cancelled = true } })
    const reading = readJsonBody(request(stream, { signal: controller.signal }), 1024, abort ? 500 : 5)
    if (abort) controller.abort()
    await assert.rejects(reading, { code: 'malformed' })
    assert.equal(cancelled, true)
    assert.equal(stream.locked, false)
  }
})

test('declared oversize and invalid UTF-8 report their distinct body errors', async () => {
  await assert.rejects(readJsonBody(request('{}', { headers: { 'content-length': '200' } }), 100, 1000), { code: 'too_large' })
  await assert.rejects(readJsonBody(request(new Uint8Array([0xff])), 100, 1000), { code: 'malformed' })
})
