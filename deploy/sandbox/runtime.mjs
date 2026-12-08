import { spawn } from 'node:child_process'
import { randomUUID } from 'node:crypto'

export const MAX_CONTENT_BYTES = 12 * 1024
export const MAX_PROTOCOL_BYTES = (MAX_CONTENT_BYTES + 100) * 6 + 1024
const label = 'org.musecanvas.sandbox=markdown-v1'
const decoder = new TextDecoder('utf-8', { fatal: true })
const baseName = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,79}\.md$/
const runID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
const unsafeText = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f\p{Surrogate}]/u

function canonicalContent(content) {
  const normalized = content.replace(/\r\n?/g, '\n')
  return normalized.endsWith('\n') ? normalized : normalized + '\n'
}

export function validPayload({ filename, content } = {}) {
  return typeof filename === 'string' && filename.endsWith('.md') && baseName.test(filename)
    && typeof content === 'string' && content.trim().length > 0
    && Buffer.byteLength(content, 'utf8') <= MAX_CONTENT_BYTES && !unsafeText.test(content)
    && Buffer.byteLength(canonicalContent(content), 'utf8') <= MAX_CONTENT_BYTES
}
export function parseJSON(bytes) {
  return JSON.parse(decoder.decode(bytes))
}
export function validRunRequest(input) {
  return input !== null && typeof input === 'object' && !Array.isArray(input)
    && Object.keys(input).length === 3 && typeof input.runId === 'string'
    && input.runId.length === 36 && runID.test(input.runId) && validPayload(input)
}

// Fixed program, never a model-supplied command. Data is only passed via stdin.
const render = `
let bytes = 0;
const chunks = [];
const deadline = setTimeout(() => process.exit(124), 10000);
process.stdin.on('data', chunk => {
  bytes += chunk.length;
  if (bytes > ${MAX_PROTOCOL_BYTES}) return process.exit(64);
  chunks.push(chunk);
});
process.stdin.on('end', () => {
  try {
    const value = JSON.parse(new TextDecoder('utf-8', {fatal:true}).decode(Buffer.concat(chunks)));
    const {filename, content} = value;
    if (typeof filename !== 'string' || !filename.endsWith('.md') || !${baseName}.test(filename) ||
      typeof content !== 'string' || !content.trim() ||
      Buffer.byteLength(content) > ${MAX_CONTENT_BYTES} || ${unsafeText}.test(content)) return process.exit(64);
    const normalized = content.replace(/\\r\\n?/g, '\\n');
    const output = normalized.endsWith('\\n') ? normalized : normalized + '\\n';
    if (Buffer.byteLength(output) > ${MAX_CONTENT_BYTES}) return process.exit(64);
    process.stdout.end(JSON.stringify({
      filename, content: output
    }), () => clearTimeout(deadline));
  } catch { process.exit(64); }
});
`

export class SandboxRuntimeError extends Error {
  constructor(code) { super(code); this.code = code }
}

function callDocker(docker, socket, args, { signal, input, maxBytes = MAX_PROTOCOL_BYTES } = {}) {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) return reject(new SandboxRuntimeError('EXECUTION_ABORTED'))
    const child = spawn(docker, ['--host', `unix://${socket}`, ...args], {
      stdio: ['pipe', 'pipe', 'pipe'],
      env: { PATH: process.env.PATH || '/usr/bin:/bin', LANG: 'C' },
      shell: false,
    })
    const stdout = []
    const stderr = []
    let bytes = 0
    let stderrBytes = 0
    let oversized = false
    const abort = () => child.kill('SIGKILL')
    signal?.addEventListener('abort', abort, { once: true })
    if (signal?.aborted) abort()
    child.stdout.on('data', chunk => {
      bytes += chunk.length
      if (bytes > maxBytes) { oversized = true; abort(); return }
      stdout.push(chunk)
    })
    child.stderr.on('data', chunk => {
      stderrBytes += chunk.length
      if (stderrBytes <= 4096) stderr.push(chunk)
    })
    child.stdin.on('error', () => {})
    child.stdin.end(input)
    child.once('error', () => reject(new SandboxRuntimeError('DOCKER_UNAVAILABLE')))
    child.once('close', code => {
      signal?.removeEventListener('abort', abort)
      if (signal?.aborted) reject(new SandboxRuntimeError('EXECUTION_ABORTED'))
      else if (oversized) reject(new SandboxRuntimeError('OUTPUT_TOO_LARGE'))
      else resolve({ code, stdout: Buffer.concat(stdout), stderr: Buffer.concat(stderr).toString('utf8') })
    })
  })
}

export function createDockerExecutor({ image, docker = 'docker', socket = '/var/run/docker.sock', invoke = callDocker, prefix = 'musecanvas-md-' }) {
  // Enforce a locally preloaded immutable image. Never use tag fallback or pull at runtime.
  if (typeof image !== 'string' || /[\r\n]/.test(image) || !/^(?:sha256:[a-f0-9]{64}|[a-z0-9][a-z0-9.:_/-]*@sha256:[a-f0-9]{64})$/.test(image)) {
    throw new Error('SANDBOX_RUNTIME_IMAGE must use an immutable sha256 image ID or repository digest')
  }
  if (typeof socket !== 'string' || !/^\/[a-zA-Z0-9._/-]+$/.test(socket) || /[\r\n]/.test(socket) || socket.split('/').includes('..')) {
    throw new Error('SANDBOX_DOCKER_SOCKET must be an absolute path to an isolated Docker Unix socket')
  }
  const call = (args, opts) => invoke(docker, socket, args, opts)
  const remove = async (name, signal = AbortSignal.timeout(5000)) => {
    const result = await call(['container', 'rm', '--force', name], { signal })
    if (result.code !== 0 && !/No such container:/i.test(result.stderr)) {
      throw new SandboxRuntimeError('CLEANUP_FAILED')
    }
  }
  return {
    // Single broker per isolated daemon. Clear explicitly labelled leftovers before listening.
    async verify() {
      const opts = { signal: AbortSignal.timeout(5000), maxBytes: 4096 }
      const runtimes = await call(['info', '--format', '{{json .Runtimes}}'], opts)
      if (runtimes.code !== 0) throw new SandboxRuntimeError('DOCKER_UNAVAILABLE')
      let supported = false
      try { supported = Object.hasOwn(parseJSON(runtimes.stdout), 'runsc') } catch {}
      if (!supported) throw new SandboxRuntimeError('RUNSC_UNAVAILABLE')
      const preloaded = await call(['image', 'inspect', '--format', '{{json .Config.Volumes}}', image], opts)
      if (preloaded.code !== 0) throw new SandboxRuntimeError('SANDBOX_IMAGE_NOT_PRELOADED')
      try {
        const volumes = parseJSON(preloaded.stdout)
        if (volumes === null || (typeof volumes === 'object' && !Object.keys(volumes).length)) return
      } catch {}
      throw new SandboxRuntimeError('SANDBOX_IMAGE_DECLARES_VOLUMES')
    },
    async recover() {
      const deadline = AbortSignal.timeout(10000)
      const result = await call(['container', 'ls', '--all', '--filter', `label=${label}`, '--format', '{{.Names}}'], {
        signal: AbortSignal.any([deadline, AbortSignal.timeout(5000)]),
      })
      if (result.code !== 0) throw new SandboxRuntimeError('DOCKER_UNAVAILABLE')
      for (const name of result.stdout.toString('utf8').split('\n').filter(Boolean)) {
        if (name.startsWith(prefix) && /^[a-z0-9-]+$/.test(name)) {
          await remove(name, AbortSignal.any([deadline, AbortSignal.timeout(5000)]))
        }
      }
    },
    async execute({ filename, content }, { signal } = {}) {
      if (!validPayload({ filename, content })) throw new SandboxRuntimeError('INVALID_INPUT')
      if (signal?.aborted) throw new SandboxRuntimeError('EXECUTION_ABORTED')
      const name = prefix + randomUUID()
      const createDeadline = AbortSignal.timeout(5000)
      try {
        const created = await call([
          'container', 'create', '--interactive', '--rm', `--name=${name}`, `--label=${label}`,
          '--runtime=runsc', '--pull=never', '--network=none', '--read-only',
          '--user=65534:65534', '--cap-drop=ALL', '--security-opt=no-new-privileges=true',
          '--no-healthcheck', '--pids-limit=64', '--memory=128m', '--memory-swap=128m', '--cpus=0.5', '--log-driver=none',
          '--entrypoint=node', image, '--eval', render,
        ], { signal: createDeadline }).catch(cause => {
          // A killed CLI does not prove the daemon did not create the container.
          // Cleanup is attempted by name below; if create timed out, require recovery
          // even when that initial removal sees no container yet.
          if (createDeadline.aborted || cause?.code === 'EXECUTION_ABORTED') {
            throw new SandboxRuntimeError('CREATE_OUTCOME_UNKNOWN')
          }
          throw cause
        })
        if (created.code !== 0) throw new SandboxRuntimeError('CONTAINER_CREATE_FAILED')
        // Business cancellation must not interrupt the daemon-side create request.
        // Check before attach, and use an independent bounded cleanup request.
        if (signal?.aborted) throw new SandboxRuntimeError('EXECUTION_ABORTED')
        const run = await call(['container', 'start', '--attach', '--interactive', name], {
          signal, input: JSON.stringify({ filename, content }),
        })
        if (run.code !== 0) throw new SandboxRuntimeError('CONTAINER_EXEC_FAILED')
        let output
        try { output = parseJSON(run.stdout) } catch { throw new SandboxRuntimeError('INVALID_OUTPUT') }
        const expected = canonicalContent(content)
        if (output?.filename !== filename || output.content !== expected || Object.keys(output).length !== 2) {
          throw new SandboxRuntimeError('INVALID_OUTPUT')
        }
        return output
      } finally {
        await remove(name).catch(() => { throw new SandboxRuntimeError('CLEANUP_FAILED') })
      }
    },
  }
}
