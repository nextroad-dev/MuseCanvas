import { setTimeout as delay } from 'node:timers/promises'
import { AGENT_SANDBOX_FILE_MAX_BYTES, isAgentSandboxMarkdownFilename, isAgentSandboxFileContent, isUuid, type JsonObject, type ToolExecutionResult } from '@musecanvas/contracts'
import type { AgentTool } from '../ports'
import { completedOutputBytes, MAX_TOOL_OUTPUT_BYTES } from './registry'

const MAX_RESPONSE_BYTES = 32 * 1024
const MAX_REQUEST_MS = 20_000
const ACTIVE_REPLAY_BACKOFF_MS = [200, 400, 800, 1600, 2400]

export const SANDBOX_TOOL_KEY = 'sandbox_run@v1'
export interface AgentSandboxPort {
  run(input: { runId: string; args: JsonObject; signal: AbortSignal; timeoutMs: number }): Promise<ToolExecutionResult>
}

export function sandboxToolDefinition(): AgentTool {
  return {
    name: 'sandbox_run', schemaVersion: 1,
    description: 'Build and verify one Markdown file in the isolated workspace. Provide a short safe .md basename and the complete Markdown body. No shell, external URLs, or code execution commands are supported.',
    parameters: {
      type: 'object', additionalProperties: false, required: ['filename', 'content'],
      properties: {
        filename: { type: 'string', minLength: 4, maxLength: 83 },
        content: { type: 'string', minLength: 1, maxLength: AGENT_SANDBOX_FILE_MAX_BYTES },
      },
    },
    permissions: ['sandbox:run'], execution: 'sandbox_remote', approval: 'never',
    budget: { maxMediaJobs: 0, maxMediaOutputs: 0, maxEstimatedCost: null },
    // The SQL-context executor must never dispatch a remote operation.
    async execute() { return failure('Sandbox requires remote execution') },
  }
}

const failure = (message: string): ToolExecutionResult => ({
  kind: 'failed', error: { code: 'TOOL_FAILED', message, retryable: false },
})
function canonicalContent(content: string): string {
  const normalized = content.replace(/\r\n?/g, '\n')
  return normalized.endsWith('\n') ? normalized : `${normalized}\n`
}
async function readBoundedJson(response: Response): Promise<unknown> {
  const reader = response.body?.getReader()
  if (!reader) throw new Error('SANDBOX_RESPONSE_EMPTY')
  try {
    const decoder = new TextDecoder('utf-8', { fatal: true })
    let bytes = 0
    let text = ''
    while (true) {
      const chunk = await reader.read()
      if (chunk.done) break
      bytes += chunk.value.byteLength
      if (bytes > MAX_RESPONSE_BYTES) throw new Error('SANDBOX_RESPONSE_TOO_LARGE')
      text += decoder.decode(chunk.value, { stream: true })
    }
    return JSON.parse(text + decoder.decode())
  } finally {
    void reader.cancel().catch(() => undefined)
    reader.releaseLock()
  }
}

/** Endpoint and credential are provisioned by the operator, never by a tool caller. */
export function createAgentSandboxPort(env: NodeJS.ProcessEnv, fetcher: typeof fetch = fetch): AgentSandboxPort | undefined {
  const base = env.AGENT_SANDBOX_URL?.trim()
  const token = env.AGENT_SANDBOX_TOKEN
  if (!base && !token) return
  if (!base || !token || !/^[A-Za-z0-9._-]{32,256}$/.test(token) || /[\r\n]/.test(token)) throw new Error('AGENT_SANDBOX_CONFIG_INVALID')
  let endpoint: URL
  try {
    const url = new URL(base)
    if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.pathname !== '/' || url.search || url.hash) throw new Error()
    endpoint = new URL('/v1/runs', url)
  } catch { throw new Error('AGENT_SANDBOX_CONFIG_INVALID') }
  return {
    async run({ runId, args, signal, timeoutMs }) {
      const { filename, content } = args
      if (!isUuid(runId) || Object.keys(args).length !== 2 || !isAgentSandboxMarkdownFilename(filename)
        || !isAgentSandboxFileContent(content)) return failure('Invalid sandbox file')
      const expected = canonicalContent(content)
      if (!isAgentSandboxFileContent(expected) || completedOutputBytes({ filename, content: expected }) > MAX_TOOL_OUTPUT_BYTES) {
        return failure('Sandbox file exceeds the size limit')
      }
      if (signal.aborted || !Number.isFinite(timeoutMs) || timeoutMs <= 0) return failure('Sandbox execution interrupted')
      try {
        const requestSignal = AbortSignal.any([signal, AbortSignal.timeout(Math.max(1, Math.min(MAX_REQUEST_MS, Math.floor(timeoutMs))))])
        const body = JSON.stringify({ runId, filename, content })
        for (let attempt = 0; ; attempt++) {
          const response = await fetcher(endpoint, {
            method: 'POST', redirect: 'error', signal: requestSignal,
            headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json', accept: 'application/json' },
            body,
          })
          const json = /^application\/json(?:\s*;|$)/i.test(response.headers.get('content-type') ?? '')
          if (response.status === 409 && json && attempt < ACTIVE_REPLAY_BACKOFF_MS.length) {
            const conflict = await readBoundedJson(response)
            // Only replay a run explicitly acknowledged as currently active.
            // A conflicting payload, unknown outcome, or generic failure is
            // not a signal to launch another attempt.
            if (conflict && typeof conflict === 'object' && 'error' in conflict && conflict.error === 'RUN_ACTIVE') {
              await delay(ACTIVE_REPLAY_BACKOFF_MS[attempt], undefined, { signal: requestSignal })
              continue
            }
            return failure('Sandbox execution failed')
          }
          if (response.status !== 200 || !json) {
            void response.body?.cancel().catch(() => undefined)
            return failure(response.status === 429 ? 'Sandbox capacity is temporarily unavailable' : 'Sandbox execution failed')
          }
          const output = await readBoundedJson(response)
          if (requestSignal.aborted || !output || typeof output !== 'object' || Array.isArray(output)
            || Object.keys(output).length !== 2 || !('filename' in output) || output.filename !== filename
            || !('content' in output) || output.content !== expected) return failure('Sandbox returned an invalid file')
          return { kind: 'completed', result: { filename, content: expected } }
        }
      } catch { return failure('Sandbox execution failed') }
    },
  }
}
