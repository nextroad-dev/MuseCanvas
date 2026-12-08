import { createHash, timingSafeEqual } from 'node:crypto'
import { createServer } from 'node:http'
import { pathToFileURL } from 'node:url'
import { createDockerExecutor, MAX_PROTOCOL_BYTES, parseJSON, validRunRequest } from './runtime.mjs'

const digest = (value) => createHash('sha256').update(value).digest()
const validToken = (value) => typeof value === 'string' && /^[a-zA-Z0-9._-]{32,256}$/.test(value) && !/[\r\n]/.test(value)
const error = (res, status, code) => send(res, status, { error: code })
function stopReading(res, status, code) {
  // Closing the connection is sufficient; a rejected body need not be drained.
  res.shouldKeepAlive = false
  return error(res, status, code)
}
function send(res, code, body) {
  if (res.destroyed || res.writableEnded) return
  res.writeHead(code, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
    'Content-Security-Policy': "default-src 'none'",
  })
  res.end(JSON.stringify(body))
}

function readRequest(req, timeoutMs) {
  return new Promise((resolve, reject) => {
    const chunks = []
    let size = 0
    const cleanup = () => {
      clearTimeout(timer)
      req.off('data', onData)
      req.off('end', onEnd)
      req.off('close', onClose)
    }
    const fail = (code) => {
      cleanup()
      req.pause()
      reject(new Error(code))
    }
    const onData = (chunk) => {
      size += chunk.length
      if (size > MAX_PROTOCOL_BYTES) fail('REQUEST_TOO_LARGE')
      else chunks.push(chunk)
    }
    const onEnd = () => { cleanup(); resolve(Buffer.concat(chunks)) }
    const onClose = () => fail('REQUEST_INCOMPLETE')
    const timer = setTimeout(() => fail('REQUEST_TIMEOUT'), timeoutMs)
    timer.unref()
    req.on('data', onData)
    req.once('end', onEnd)
    req.once('close', onClose)
  })
}

export function createSandboxServer({ token, executor, timeoutMs = 12000, ingressTimeoutMs = 5000, maxActive = 2, cacheTTL = 15 * 60000, cacheCap = 64 }) {
  if (!validToken(token)) throw new Error('SANDBOX_RUNTIME_TOKEN must be 32–256 URL-safe characters')
  const auth = digest(`Bearer ${token}`)
  const active = new Map()
  const completed = new Map()
  let healthy = true
  let shuttingDown = false
  let closePromise
  const prune = () => {
    const now = performance.now()
    for (const [id, value] of completed) if (now >= value.expires) completed.delete(id)
  }
  const pruning = setInterval(prune, Math.max(10, Math.min(cacheTTL, 60_000)))
  pruning.unref()
  const server = createServer({
    headersTimeout: 5000,
    requestTimeout: 5000,
    keepAliveTimeout: 3000,
    maxHeaderSize: 4096,
    connectionsCheckingInterval: 1000,
  })
  const handle = async (req, res, shouldContinue = false) => {
    // Node can emit request-level errors after a rejected/abandoned body.
    req.on('error', () => {})
    const authorization = req.headers.authorization
    if (typeof authorization !== 'string' || authorization.length > 263
      || !timingSafeEqual(digest(authorization), auth)) {
      return stopReading(res, 401, 'UNAUTHORIZED')
    }
    if (req.method === 'GET' && req.url === '/healthz') {
      if (req.headers['transfer-encoding'] || Number(req.headers['content-length']) > 0 || shouldContinue) {
        return stopReading(res, 400, 'INVALID_INPUT')
      }
      return healthy && !shuttingDown ? send(res, 200, { ok: true }) : error(res, 503, 'RUNTIME_UNAVAILABLE')
    }
    if (req.method !== 'POST' || req.url !== '/v1/runs') {
      return stopReading(res, 404, 'NOT_FOUND')
    }
    if (!healthy || shuttingDown) {
      return stopReading(res, 503, 'RUNTIME_UNAVAILABLE')
    }
    if (!/^application\/json(?:\s*;|$)/i.test(req.headers['content-type'] || '')) {
      return stopReading(res, 415, 'JSON_REQUIRED')
    }
    if (req.headers['content-length'] && Number(req.headers['content-length']) > MAX_PROTOCOL_BYTES) {
      return stopReading(res, 413, 'REQUEST_TOO_LARGE')
    }
    if (shouldContinue) res.writeContinue()
    let input
    try { input = parseJSON(await readRequest(req, ingressTimeoutMs)) }
    catch (cause) {
      if (cause?.message === 'REQUEST_TOO_LARGE') return stopReading(res, 413, 'REQUEST_TOO_LARGE')
      if (cause?.message === 'REQUEST_TIMEOUT') return stopReading(res, 408, 'REQUEST_TIMEOUT')
      return stopReading(res, 400, 'INVALID_INPUT')
    }
    if (res.destroyed) return
    // The service may have tripped or started shutting down while this body was in flight.
    if (!healthy || shuttingDown) return stopReading(res, 503, 'RUNTIME_UNAVAILABLE')
    if (!validRunRequest(input)) return error(res, 400, 'INVALID_INPUT')
    const { runId: userRunId, filename, content } = input
    const runId = userRunId.toLowerCase()
    const signature = digest(JSON.stringify([filename, content])).toString('hex')
    prune()
    const prior = completed.get(runId)
    if (prior) {
      return prior.signature === signature ? send(res, 200, prior.output) : error(res, 409, 'RUN_CONFLICT')
    }
    const pending = active.get(runId)
    if (pending) return error(res, 409, pending.signature === signature ? 'RUN_ACTIVE' : 'RUN_CONFLICT')
    if (active.size >= maxActive) return error(res, 429, 'CAPACITY_EXHAUSTED')

    const stop = new AbortController()
    const deadline = AbortSignal.timeout(timeoutMs)
    const signal = AbortSignal.any([stop.signal, deadline])
    res.once('close', () => { if (!res.writableEnded) stop.abort() })
    if (res.destroyed) stop.abort()
    let settled
    const done = new Promise(resolve => { settled = resolve })
    active.set(runId, { signature, stop, done })
    try {
      const output = await executor.execute({ runId, filename, content }, { signal })
      if (shuttingDown) return stopReading(res, 503, 'RUNTIME_UNAVAILABLE')
      if (deadline.aborted) return error(res, 504, 'EXECUTION_TIMEOUT')
      if (stop.signal.aborted) return
      completed.set(runId, { signature, output, expires: performance.now() + cacheTTL })
      while (completed.size > cacheCap) completed.delete(completed.keys().next().value)
      send(res, 200, output)
    } catch (cause) {
      if (cause?.code === 'CLEANUP_FAILED' || cause?.code === 'CREATE_OUTCOME_UNKNOWN') {
        // Fail closed until an operator restarts and recovery confirms the daemon is clean.
        healthy = false
        console.error('sandbox daemon operation requires reconciliation; execution disabled until recovery')
      }
      if (shuttingDown) return stopReading(res, 503, 'RUNTIME_UNAVAILABLE')
      if (!stop.signal.aborted) {
        if (deadline.aborted) error(res, 504, 'EXECUTION_TIMEOUT')
        else error(res, 502, 'EXECUTION_FAILED')
      }
    } finally { active.delete(runId); settled() }
  }
  server.on('request', handle)
  // Otherwise Node sends 100 Continue before the application can reject the request.
  server.on('checkContinue', (req, res) => handle(req, res, true))
  // Prevent authenticated/untrusted slow requests from growing without bound on the private node.
  server.maxConnections = 32
  server.maxRequestsPerSocket = 16
  return {
    server,
    close() {
      if (closePromise) return closePromise
      shuttingDown = true
      clearInterval(pruning)
      completed.clear()
      const tasks = [...active.values()]
      for (const job of tasks) job.stop.abort()
      closePromise = Promise.all([
        new Promise(resolve => server.close(resolve)),
        ...tasks.map(job => job.done),
      ]).then(() => undefined)
      return closePromise
    },
  }
}

async function main() {
  const token = process.env.SANDBOX_RUNTIME_TOKEN
  if (!validToken(token)) throw new Error('SANDBOX_RUNTIME_TOKEN must be 32–256 URL-safe characters')
  const port = Number(process.env.SANDBOX_RUNTIME_PORT || '9030')
  if (!Number.isSafeInteger(port) || port < 1024 || port > 65535) throw new Error('Invalid sandbox port')
  const executor = createDockerExecutor({
    image: process.env.SANDBOX_RUNTIME_IMAGE,
    socket: process.env.SANDBOX_DOCKER_SOCKET,
  })
  await executor.verify()
  await executor.recover()
  const { server, close } = createSandboxServer({ token, executor })
  server.listen(port, '127.0.0.1', () => console.log(`sandbox ready on loopback port ${port}`))
  process.once('SIGTERM', close)
  process.once('SIGINT', close)
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((cause) => { console.error(cause.message); process.exitCode = 1 })
}
