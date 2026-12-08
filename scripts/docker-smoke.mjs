import { spawnSync } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))
const variants = ['compose.yaml', 'compose.dev.yaml', 'compose.prod.yaml', 'compose.images.yaml']
const localSocket = /^(?:unix:\/\/\/|npipe:\/\/\/\/\.\/pipe\/)/i
const nodeProbe = String.raw`(async () => {
  const ready = await fetch('http://nginx/api/health/ready', { signal: AbortSignal.timeout(4000) });
  const body = await ready.json();
  if (!ready.ok || body?.data?.status !== 'ready' || body.data.setupComplete !== false) {
    throw new Error('Unexpected readiness of the fresh installation');
  }
  for (const url of ['http://nginx/', 'http://nginx/setup', 'http://minio:9000/minio/health/ready', 'http://mailpit:8025/api/v1/messages']) {
    const response = await fetch(url, { signal: AbortSignal.timeout(4000) });
    if (!response.ok) throw new Error(url + ' returned ' + response.status);
    await response.body?.cancel();
  }
  console.log('PASS: gateway / setup / API readiness / MinIO / Mailpit');
})().catch(error => { console.error(error.message); process.exitCode = 1 })`

/** Restrict test settings: do not inherit .env, app provider, or production bootstrap variables. */
export function smokeEnvironment(env) {
  const allowed = new Set([
    'PATH', 'PATHEXT', 'HOME', 'USERPROFILE', 'SYSTEMROOT', 'WINDIR', 'COMSPEC',
    'APPDATA', 'LOCALAPPDATA', 'TMP', 'TEMP', 'TMPDIR', 'XDG_CONFIG_HOME',
    'XDG_RUNTIME_DIR', 'DOCKER_CONFIG', 'DOCKER_CONTEXT', 'DOCKER_HOST',
    'HTTP_PROXY', 'HTTPS_PROXY', 'NO_PROXY', 'http_proxy', 'https_proxy', 'no_proxy',
  ])
  return Object.fromEntries(Object.entries(env).filter(([key]) => allowed.has(key.toUpperCase())))
}

export function runDockerSmoke({
  env = process.env, run = spawnSync, random = randomBytes, print = console.log,
} = {}) {
  const dockerEnv = smokeEnvironment(env)
  const invoke = (args, options = {}) => {
    const result = run('docker', args, {
      cwd: root, env: dockerEnv, encoding: 'utf8', timeout: 15_000,
      stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 8 * 1024 * 1024, ...options,
    })
    if (result.error?.code === 'ENOENT') throw new Error('Docker CLI is not installed; no containers were started.')
    if (result.error || result.status !== 0) {
      // Do not echo raw daemon errors: they may contain provisioned credentials.
      throw new Error(`Docker command failed (${args[0]}${args[0] === 'compose' ? ' ' + (args.find(a => ['config', 'up', 'exec', 'down'].includes(a)) ?? '') : ''}).`)
    }
    return String(result.stdout ?? '').trim()
  }

  // Do not accidentally run on a configured remote Docker context.
  const explicitHost = dockerEnv.DOCKER_CONTEXT ? '' : (dockerEnv.DOCKER_HOST ?? '')
  const endpoint = explicitHost || invoke(['context', 'inspect', '--format', '{{.Endpoints.docker.Host}}'])
  if (!localSocket.test(endpoint)) throw new Error('Refusing to touch a non-local Docker endpoint.')
  invoke(['info', '--format', '{{.ServerVersion}}'])
  const version = invoke(['compose', 'version', '--short'])
  const [, major, minor, patch] = version.match(/^v?(\d+)\.(\d+)\.(\d+)/) ?? []
  if (!major || Number(major) < 2 || (Number(major) === 2 && (Number(minor) < 24 || (Number(minor) === 24 && Number(patch) < 4)))) {
    throw new Error('Docker Compose 2.24.4+ is required for the no-host-port override.')
  }

  const project = `musecanvas-smoke-${random(6).toString('hex')}`
  const dir = mkdtempSync(join(tmpdir(), 'musecanvas-docker-smoke-'))
  const envFile = join(dir, 'synthetic.env')
  const override = join(dir, 'loopback-only.yaml')
  const standard = ['compose', '--project-directory', root, '--project-name', project, '--env-file', envFile]
  const runArgs = [...standard, '-f', 'deploy/compose.yaml', '-f', override]
  let started = false
  let failure
  let preserve = false
  try {
    const fixture = ['APP_MASTER_KEY', 'POSTGRES_PASSWORD', 'MINIO_ROOT_PASSWORD']
      .map(key => `${key}=${random(32).toString('hex')}`)
      .concat('AGENT_CORE_ENABLED=false', 'AGENT_CORE_ADMISSION_READY=false', 'ALLOW_PLUGIN_UPLOAD=false',
        'AGENT_SANDBOX_URL=', 'AGENT_SANDBOX_TOKEN=', 'OTEL_EXPORTER_OTLP_ENDPOINT=')
    writeFileSync(envFile, fixture.join('\n') + '\n', { mode: 0o600 })
    writeFileSync(override, 'services:\n  nginx:\n    ports: !reset []\n  minio:\n    ports: !reset []\n  mailpit:\n    ports: !reset []\n', { mode: 0o600 })
    for (const file of variants) invoke([...standard, '-f', `deploy/${file}`, 'config', '--quiet'])
    const rendered = JSON.parse(invoke([...runArgs, 'config', '--format', 'json']))
    if (Object.values(rendered.services).some(service =>
      service.ports?.length || service.network_mode === 'host' || service.privileged || service.container_name
    ) || [...Object.values(rendered.volumes ?? {}), ...Object.values(rendered.networks ?? {})].some(resource =>
      resource.external || typeof resource.name !== 'string' || !resource.name.startsWith(project + '_')
    )) throw new Error('Unsafe smoke configuration: host exposure or a shared resource was detected.')

    print(`PASS: four Compose configurations; isolated project ${project}, no published ports`)
    started = true // cleanup even if Compose starts only some services
    invoke([...runArgs, 'up', '--build', '-d', '--wait', '--wait-timeout', '240'], { timeout: 30 * 60_000 })
    print(invoke([...runArgs, 'exec', '-T', 'api', 'node', '-e', nodeProbe]))
    const migration = invoke([...runArgs, 'exec', '-T', 'postgres', 'psql', '-XAt', '-v', 'ON_ERROR_STOP=1', '-U',
      'musecanvas', '-d', 'musecanvas', '-c', "SELECT count(*) FROM schema_migrations WHERE version = '0048';"])
    if (migration !== '1') throw new Error('Migration 0048 was not found exactly once.')
    if (invoke([...runArgs, 'exec', '-T', 'redis', 'redis-cli', 'ping']) !== 'PONG') throw new Error('Redis did not answer PONG.')
    invoke([...runArgs, 'exec', '-T', 'worker', 'node', '-e',
      "fetch('http://127.0.0.1:3010/health',{signal:AbortSignal.timeout(4000)}).then(r=>{if(!r.ok)process.exitCode=1}).catch(()=>{process.exitCode=1})"])
    print('PASS: PostgreSQL migration 0048 / Redis / Worker readiness')
  } catch (error) {
    failure = error
  } finally {
    if (started) {
      try { invoke([...runArgs, 'down', '--volumes'], { timeout: 120_000 }) }
      catch {
        preserve = true
        const cleanup = new Error(`Cleanup could not be confirmed for isolated project ${project}; temporary config kept at ${dir}.`)
        failure = failure ? new AggregateError([failure, cleanup], 'Smoke and cleanup failed') : cleanup
      }
    }
    if (!preserve) rmSync(dir, { recursive: true, force: true })
  }
  if (failure) throw failure
  print('PASS: local Docker boot smoke only; user workflows, real model calls and gVisor were not exercised')
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try { runDockerSmoke() }
  catch (error) {
    for (const issue of error instanceof AggregateError ? error.errors : [error]) console.error(issue.message)
    process.exitCode = 1
  }
}
