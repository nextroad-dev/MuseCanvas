export class JsonBodyError extends Error {
  constructor(readonly code: 'malformed' | 'too_large') {
    super(code)
  }
}

/** Read the actual stream bytes; Content-Length is only an early rejection hint. */
export async function readJsonBody(request: Request, maxBytes: number, timeoutMs: number): Promise<unknown> {
  const length = request.headers.get('content-length')
  if (length !== null) {
    if (!/^\d+$/.test(length)) throw new JsonBodyError('malformed')
    if (Number(length) > maxBytes) throw new JsonBodyError('too_large')
  }
  if (!request.body || request.signal.aborted) throw new JsonBodyError('malformed')

  const reader = request.body.getReader()
  const chunks: Uint8Array[] = []
  let bytes = 0
  let interrupted = false
  // Cancelling resolves pending reads without waiting for upstream cleanup.
  const cancel = () => { void reader.cancel().catch(() => undefined) }
  const interrupt = () => { interrupted = true; cancel() }
  const timer = setTimeout(interrupt, timeoutMs)
  request.signal.addEventListener('abort', interrupt, { once: true })
  try {
    for (;;) {
      if (interrupted || request.signal.aborted) throw new JsonBodyError('malformed')
      const part = await reader.read()
      if (part.done) break
      bytes += part.value.byteLength
      if (bytes > maxBytes) {
        cancel()
        throw new JsonBodyError('too_large')
      }
      chunks.push(part.value)
    }
    if (interrupted || request.signal.aborted) throw new JsonBodyError('malformed')
    const text = new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(chunks, bytes))
    return JSON.parse(text) as unknown
  } catch (error) {
    if (error instanceof JsonBodyError) throw error
    throw new JsonBodyError('malformed')
  } finally {
    clearTimeout(timer)
    request.signal.removeEventListener('abort', interrupt)
    reader.releaseLock()
  }
}
