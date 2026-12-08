import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { request as httpRequest } from 'node:http'
import { setTimeout as delay } from 'node:timers/promises'
import test from 'node:test'
import { createDockerExecutor, MAX_CONTENT_BYTES, MAX_PROTOCOL_BYTES } from './runtime.mjs'
import { createSandboxServer } from './server.mjs'

const token = 'fixture-token-not-a-secret-000000000'
const image = 'sha256:' + 'a'.repeat(64)
const input = () => ({ runId: randomUUID(), filename: 'release-notes.md', content: '# 发布说明\r\nHello' })
const auth = { authorization: 'Bearer ' + token, 'content-type': 'application/json' }

async function fixture(t, executor, config = {}) {
  const { server, close } = createSandboxServer({ token, executor, ...config })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  t.after(() => { server.closeAllConnections(); return close() })
  const url = `http://127.0.0.1:${server.address().port}`
  return { url, close, post: (data, extras) => fetch(url + '/v1/runs', {
    method: 'POST', headers: auth, body: JSON.stringify(data), ...extras,
  }) }
}

test('validates request and authenticates before execution; completed replay is memoized', async t => {
  let calls = 0
  const { post } = await fixture(t, { async execute({ filename, content }) { calls++; return { filename, content } } })
  const request = input()
  assert.equal((await post(request, { headers: {} })).status, 401)
  for (const invalid of [
    { ...request, filename: '../report.md' }, { ...request, filename: 'x.html' },
    { ...request, content: 'a'.repeat(25000) }, { ...request, content: '\ud800' },
    { ...request, content: '\0' }, { ...request, command: 'sh' }, { ...request, runId: 'arbitrary' },
  ]) assert.equal((await post(invalid)).status, 400)
  assert.equal((await post({ ...request, content: 'x'.repeat(150000) })).status, 413)
  assert.equal(calls, 0)
  for (let i = 0; i < 2; i++) {
    const res = await post(request)
    assert.equal(res.status, 200)
    assert.equal(res.headers.get('cache-control'), 'no-store')
    assert.deepEqual(await res.json(), { filename: request.filename, content: request.content })
  }
  assert.equal(calls, 1)
  const conflict = await post({ ...request, content: 'different' })
  assert.equal(conflict.status, 409)
  assert.deepEqual(await conflict.json(), { error: 'RUN_CONFLICT' })
})

test('reserves concurrent capacity, reports active duplicates and times out execution', async t => {
  let stopped = 0
  let started
  const running = new Promise(resolve => { started = resolve })
  const { post } = await fixture(t, {
    async execute(data, { signal }) {
      started()
      await new Promise(resolve => signal.addEventListener('abort', resolve, { once: true }))
      stopped++
      throw new Error('stopped')
    },
  }, { timeoutMs: 400, maxActive: 1 })
  const first = input()
  const pending = post(first)
  await running
  const duplicate = await post(first)
  assert.equal(duplicate.status, 409)
  assert.deepEqual(await duplicate.json(), { error: 'RUN_ACTIVE' })
  assert.equal((await post(input())).status, 429)
  assert.equal((await pending).status, 504)
  assert.equal(stopped, 1)
})

test('disconnect clears active run and does not cache late completion', async t => {
  let calls = 0
  let ready
  let done
  const started = new Promise(resolve => { ready = resolve })
  const aborted = new Promise(resolve => { done = resolve })
  const { post } = await fixture(t, {
    async execute({ filename, content }, { signal }) {
      if (++calls === 1) {
        ready()
        await new Promise(resolve => signal.addEventListener('abort', resolve, { once: true }))
        done()
      }
      return { filename, content }
    },
  })
  const request = input()
  const stop = new AbortController()
  const pending = post(request, { signal: stop.signal })
  await started
  stop.abort()
  await assert.rejects(pending, { name: 'AbortError' })
  await aborted
  const retry = await post(request)
  assert.equal(retry.status, 200)
  assert.equal(calls, 2)
})

test('cleanup failure trips the service and rejects subsequent runs', async t => {
  const { post, url } = await fixture(t, {
    async execute() { throw Object.assign(new Error('fixture'), { code: 'CLEANUP_FAILED' }) },
  })
  assert.equal((await post(input())).status, 502)
  assert.equal((await post(input())).status, 503)
  assert.equal((await fetch(url + '/healthz', { headers: auth })).status, 503)
})

test('Docker adapter always specifies gVisor and isolation; executes actual fixed Node program in test fixture', async () => {
  const calls = []
  let fixedProgram
  const executor = createDockerExecutor({ image, async invoke(binary, socket, args, opts) {
    calls.push(args)
    if (args[1] === 'create') fixedProgram = args.at(-1)
    if (args[1] === 'start') {
      const result = spawnSync(process.execPath, ['--eval', fixedProgram], { input: opts.input })
      return { code: result.status, stdout: result.stdout, stderr: result.stderr.toString() }
    }
    return { code: 0, stdout: Buffer.alloc(0), stderr: '' }
  } })
  const request = { ...input(), content: '# hello\r\nstray\r\n正文 \$(not code)' }
  assert.deepEqual(await executor.execute(request), { filename: request.filename, content: '# hello\nstray\n正文 \$(not code)\n' })
  assert.deepEqual(calls.map(args => args[1]), ['create', 'start', 'rm'])
  for (const flag of ['--runtime=runsc','--network=none','--read-only','--cap-drop=ALL','--pull=never','--user=65534:65534']) assert.ok(calls[0].includes(flag))
  assert.equal(calls[0].some(arg => /^(?:--volume|--mount|--privileged|--publish)/.test(arg)), false)
  assert.throws(() => createDockerExecutor({ image: 'node:22' }), /immutable/)
})

test('Docker failure and cancellation still clean up by unique name; restart recovery targets only labelled names', async () => {
  const calls = []
  const executor = createDockerExecutor({ image, async invoke(binary, socket, args) {
    calls.push(args)
    if (args[1] === 'ls') return { code: 0, stdout: Buffer.from('musecanvas-md-leftover\nunrelated\n'), stderr: '' }
    if (args[1] === 'start') throw new Error('simulated cancellation')
    return { code: 0, stdout: Buffer.alloc(0), stderr: '' }
  } })
  await executor.recover()
  assert.deepEqual(calls[0].slice(0, 5), ['container', 'ls', '--all', '--filter', 'label=org.musecanvas.sandbox=markdown-v1'])
  assert.deepEqual(calls[1], ['container', 'rm', '--force', 'musecanvas-md-leftover'])
  await assert.rejects(executor.execute(input()), /simulated cancellation/)
  assert.equal(calls.at(-1).at(-1), calls.at(-2).at(-1))
  // Give no open timer handles to the test runner.
  await delay(1)
})

test('startup probes refuse runtime and images that could downgrade isolation', async () => {
  const inspect = ({ runsc, volumes }) => createDockerExecutor({ image, async invoke(binary, socket, args) {
    if (args[0] === 'info') return { code: 0, stdout: Buffer.from(JSON.stringify(runsc ? { runsc: { path: 'runsc' } } : {})) }
    return { code: 0, stdout: Buffer.from(JSON.stringify(volumes)) }
  } })
  await assert.rejects(inspect({ runsc: false, volumes: null }).verify(), /RUNSC_UNAVAILABLE/)
  await assert.rejects(inspect({ runsc: true, volumes: { '/data': {} } }).verify(), /SANDBOX_IMAGE_DECLARES_VOLUMES/)
  await inspect({ runsc: true, volumes: null }).verify()
})

function rawPost(url, headers) {
  let req
  const response = new Promise((resolve, reject) => {
    req = httpRequest(url + '/v1/runs', { method: 'POST', headers: {
      ...auth, 'transfer-encoding': 'chunked', ...headers,
    } }, incoming => {
      const chunks = []
      incoming.on('data', chunk => chunks.push(chunk))
      incoming.once('error', reject)
      incoming.on('end', () => resolve({
        status: incoming.statusCode, body: JSON.parse(Buffer.concat(chunks).toString()),
        connection: incoming.headers.connection,
      }))
    })
    req.once('error', reject)
  })
  return { req, response }
}

test('headers rejection precedes 100 Continue and oversized streaming bodies close the connection', async t => {
  const { url } = await fixture(t, { async execute() { assert.fail('no work should be admitted') } })
  const denied = rawPost(url, { authorization: 'Bearer invalid', expect: '100-continue' })
  let sentContinue = false
  denied.req.on('continue', () => { sentContinue = true })
  denied.req.flushHeaders()
  assert.deepEqual(await denied.response, { status: 401, body: { error: 'UNAUTHORIZED' }, connection: 'close' })
  assert.equal(sentContinue, false)

  const oversized = rawPost(url)
  oversized.req.write('x'.repeat(MAX_PROTOCOL_BYTES + 1))
  assert.deepEqual(await oversized.response, { status: 413, body: { error: 'REQUEST_TOO_LARGE' }, connection: 'close' })
})

test('partial HTTP body has a dedicated deadline; normalized output cannot exceed the shared limit', async t => {
  const { url, post } = await fixture(t, { async execute() { assert.fail('no work should be admitted') } }, { ingressTimeoutMs: 100 })
  const partial = rawPost(url)
  partial.req.write('{"unfinished":')
  assert.deepEqual(await partial.response, { status: 408, body: { error: 'REQUEST_TIMEOUT' }, connection: 'close' })
  assert.equal((await post({ ...input(), content: 'a'.repeat(MAX_CONTENT_BYTES) })).status, 400)
})

test('an admitted body cannot start Docker work after the fail-closed latch trips', async t => {
  let calls = 0
  const { url, post } = await fixture(t, {
    async execute() {
      calls++
      throw Object.assign(new Error('fixture'), { code: 'CREATE_OUTCOME_UNKNOWN' })
    },
  })
  const partial = rawPost(url, { expect: '100-continue' })
  const continued = new Promise(resolve => partial.req.once('continue', resolve))
  partial.req.flushHeaders()
  await continued
  assert.equal((await post(input())).status, 502)
  partial.req.end(JSON.stringify(input()))
  assert.deepEqual(await partial.response, { status: 503, body: { error: 'RUNTIME_UNAVAILABLE' }, connection: 'close' })
  assert.equal(calls, 1)
})

test('graceful shutdown returns a response after forcing cleanup of connected in-flight runs', async t => {
  let started
  const running = new Promise(resolve => { started = resolve })
  let cleaned = false
  const { post, close } = await fixture(t, {
    async execute(data, { signal }) {
      started()
      await new Promise(resolve => signal.addEventListener('abort', resolve, { once: true }))
      await delay(20)
      cleaned = true
      throw new Error('stopped')
    },
  })
  const pending = post(input())
  await running
  const closed = close()
  assert.equal(close(), closed)
  const result = await pending
  assert.equal(result.status, 503)
  assert.equal(cleaned, true)
  await closed
})

test('Docker timed-out create attempts cleanup and does not start a container or certify its absence', async () => {
  const calls = []
  const executor = createDockerExecutor({ image, async invoke(binary, socket, args) {
    calls.push(args)
    if (args[1] === 'create') throw Object.assign(new Error('fixture timeout'), { code: 'EXECUTION_ABORTED' })
    return { code: 1, stderr: 'Error response from daemon: No such container: ' + args.at(-1) }
  } })
  await assert.rejects(executor.execute(input()), { code: 'CREATE_OUTCOME_UNKNOWN' })
  assert.deepEqual(calls.map(args => args[1]), ['create', 'rm'])
})
