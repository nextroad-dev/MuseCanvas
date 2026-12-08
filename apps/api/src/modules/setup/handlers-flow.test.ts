import assert from 'node:assert/strict'
import { mkdtemp, readdir, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test, { type TestContext } from 'node:test'
import { db, REQUIRED_COMPLETION_SECTIONS } from '@musecanvas/database'
import { decryptForPurpose, hmacForPurpose } from '@musecanvas/providers'
import { NextRequest } from 'next/server'
import nodemailer from 'nodemailer'
import { hashOtp, hashToken } from '../../auth/security'
import { invalidateRuntimeSettings } from '../settings/runtime'
import { handleSetupPost, setupConfig, setupStatus } from './handlers'

const time = new Date('2026-01-01T00:00:00Z')
const actorId = '00000000-0000-4000-8000-000000000007'
const templateId = '00000000-0000-4000-8000-000000000008'
const nowIso = time.toISOString()

function request(path: string, input?: unknown, cookie?: string, addr = '192.0.2.2') {
  const headers: Record<string, string> = { 'x-real-ip': addr }
  if (cookie) headers.cookie = `muse_setup=${cookie}`
  if (input !== undefined) headers['content-type'] = 'application/json'
  return new NextRequest(`https://muse.test/api/${path}`, input === undefined ? {
    headers,
  } : { method: 'POST', body: JSON.stringify(input), headers })
}

async function post(path: string, input?: unknown, cookie?: string, addr?: string) {
  const result = await handleSetupPost(request(path, input, cookie, addr), path)
  assert.ok(result, path)
  return result
}

async function payload(response: Response, expected: number, errorCode?: string) {
  const value = await response.json()
  assert.equal(response.status, expected, JSON.stringify(value))
  if (errorCode) assert.equal(value.error.code, errorCode)
  else assert.equal(value.success, true)
  return value.data
}

function fixture(t: TestContext) {
  const env = {
    APP_MASTER_KEY: '0123456789abcdef'.repeat(4),
    SETUP_CLAIM_REQUIRED: 'false',
    DATABASE_URL: 'postgresql://fixture:fixture@127.0.0.1:1/muse',
    REDIS_URL: 'redis://127.0.0.1:1',
    NODE_ENV: 'test',
    SMTP_HOST: '', SMTP_PORT: '', SMTP_USER: '', SMTP_PASS: '', SMTP_FROM: '', SMTP_FROM_NAME: '',
  }
  const restore = Object.keys(env).map(k => [k, process.env[k]] as const)
  Object.assign(process.env, env)
  invalidateRuntimeSettings()
  t.mock.method(console, 'error', () => {})
  const probe = { verify: 0, close: 0, fail: false, sendFails: false, mail: [] as { to: string; text: string }[] }
  t.mock.method(nodemailer, 'createTransport', () => ({
    async verify() { probe.verify++; if (probe.fail) throw new Error('fixture mail failure'); return true },
    close() { probe.close++ },
    async sendMail(mail: { to: string; text: string }) {
      if (probe.sendFails) throw new Error('fixture send failure')
      probe.mail.push(mail)
    },
  }))
  t.after(() => {
    for (const [k, v] of restore) {
      if (v === undefined) delete process.env[k]
      else process.env[k] = v
    }
    invalidateRuntimeSettings()
  })

  type Row = Record<string, unknown>
  const state = {
    onboarding: {
      status: 'pending', config_revision: 1, updated_at: time, completed_at: null,
      ...Object.fromEntries(['bootstrap', 'site', 'smtp', 'admin', 'storage', 'providers', 'models', 'oauth', 'templates', 'runtime'].map(k => [`${k}_status`, 'pending'])),
    } as Row,
    admin: undefined as Row | undefined,
    claim: null as string | null,
    setupSession: null as string | null,
    challenge: undefined as Row | undefined,
    site: undefined as Row | undefined,
    smtp: undefined as Row | undefined,
    storage: undefined as Row | undefined,
    runtime: undefined as Row | undefined,
    template: undefined as Row | undefined,
    entries: [] as Row[],
    failWrite: null as RegExp | null,
  }
  const calls: { sql: string; args: unknown[] }[] = []
  const l = (value: Row | undefined) => ({ rows: value ? [value] : [] })
  async function query(raw: string, args: unknown[] = []) {
    const sql = raw.replace(/\s+/g, ' ').trim()
    calls.push({ sql, args })
    if (state.failWrite?.test(sql)) throw new Error('fixture persistence failure')
    if (['BEGIN', 'COMMIT', 'ROLLBACK'].includes(sql) || sql.startsWith('SELECT pg_advisory_xact_lock') || sql.startsWith('INSERT INTO audit_logs')) return { rows: [] }
    if (sql.startsWith('SELECT * FROM onboarding_state')) return l(state.onboarding)
    if (sql.includes('SELECT config_revision FROM onboarding_state')) return l({ config_revision: state.onboarding.config_revision })
    if (sql.includes('SELECT 1 FROM onboarding_state')) return l(state.onboarding.status !== 'complete' ? { pending: true } : undefined)
    if (sql.includes('SELECT count(*)::int AS cnt FROM users')) return l({ cnt: state.admin ? 1 : 0 })
    if (sql.includes('SELECT 1 FROM users WHERE role')) return l(state.admin ? { exists: true } : undefined)
    if (sql.includes('SET status = \'complete\', completed_at')) {
      Object.assign(state.onboarding, { completed_at: time, status: 'complete' })
      return l(state.onboarding)
    }
    if (sql.includes('SET claim_consumed_at')) {
      if (args[0] !== state.claim) return l(undefined)
      state.claim = null
      return l(state.onboarding)
    }
    if (sql.includes('SET claim_attempts')) return l(undefined)
    if (sql.includes('UPDATE onboarding_state SET') && sql.includes('config_revision = config_revision + 1')) {
      const column = sql.match(/SET (\w+_status) = \$1/)?.[1]
      if (column) state.onboarding[column] = args[0]
      state.onboarding.config_revision = Number(state.onboarding.config_revision) + 1
      return l(state.onboarding)
    }
    if (sql.startsWith('INSERT INTO setup_sessions')) {
      state.setupSession = String(args[0])
      return l({ token_hash: args[0], expires_at: time, created_at: time, consumed_at: null, id: 'setup-session' })
    }
    if (sql.startsWith('SELECT * FROM setup_sessions')) {
      return l(args[0] === state.setupSession ? { token_hash: args[0], expires_at: time, created_at: time, consumed_at: null, id: 'setup-session' } : undefined)
    }
    if (sql.startsWith('UPDATE setup_sessions')) {
      if (args.length) assert.equal(args[0], state.setupSession)
      return l(undefined)
    }
    if (sql.startsWith('SELECT * FROM app_settings')) return l(state.site)
    if (sql.startsWith('UPDATE app_settings')) return l(state.site = { site_name: args[0], site_url: args[1], updated_at: time, revision: 4 })
    if (sql.startsWith('SELECT * FROM smtp_settings')) return l(state.smtp)
    if (sql.startsWith('UPDATE smtp_settings')) {
      const [host, port, tls_mode, username, from_address, from_name, status, password_encrypted, password_fingerprint, encryption_key_id] = args
      return l(state.smtp = { host, port, tls_mode, username, from_address, from_name, status, password_encrypted, password_fingerprint, encryption_key_id, revision: 4, updated_at: time })
    }
    if (sql.startsWith('SELECT * FROM object_storage_settings')) return l(state.storage)
    if (sql.startsWith('UPDATE object_storage_settings')) {
      const [endpoint, public_endpoint, region, bucket, access_key_id, signed_url_ttl_seconds, status, secret_encrypted, secret_fingerprint, encryption_key_id, , storage_driver, local_root] = args
      return l(state.storage = { endpoint, public_endpoint, region, bucket, access_key_id, signed_url_ttl_seconds, status, secret_encrypted, secret_fingerprint, encryption_key_id, storage_driver, local_root, revision: 4, updated_at: time })
    }
    if (sql.startsWith('SELECT * FROM runtime_settings')) return l(state.runtime)
    if (sql.startsWith('UPDATE runtime_settings')) {
      const [upload_ttl_seconds, signed_url_ttl_seconds, max_image_bytes, max_total_bytes, max_inputs, provider_timeout_ms, max_output_bytes, job_lease_ms] = args
      return l(state.runtime = { upload_ttl_seconds, signed_url_ttl_seconds, max_image_bytes, max_total_bytes, max_inputs, provider_timeout_ms, max_output_bytes, job_lease_ms, revision: 4, updated_at: time })
    }
    if (sql.startsWith('SELECT COALESCE(MAX(version)')) return l({ v: 5 })
    if (sql.startsWith('INSERT INTO prompt_template_sets')) {
      const [name, version, entry_count, content_digest, created_by] = args
      return l(state.template = { id: templateId, name, version, entry_count, content_digest, created_by, created_at: time, updated_at: time, is_active: false, index_path: 'db' })
    }
    if (sql.startsWith('UPDATE prompt_template_sets')) return l(undefined)
    if (sql.includes('FROM prompt_template_sets') && sql.includes('is_active')) return l(state.template)
    if (sql.includes('FROM prompt_template_entries')) return { rows: state.entries }
    if (sql.startsWith('INSERT INTO prompt_template_entries')) {
      const [set_id, name, description, path, content_sha256, instruction, sort_order] = args
      const row = { id: String(state.entries.length), set_id, name, description, path, content_sha256, instruction, sort_order, created_at: time, updated_at: time }
      state.entries.push(row)
      return l(row)
    }
    if (sql.startsWith('INSERT INTO otp_challenges')) return l(state.challenge = { id: 'challenge', email: args[0], code_hash: args[1], attempts: 0 })
    if (sql.startsWith('SELECT * FROM otp_challenges')) return l(state.challenge)
    if (sql.startsWith('UPDATE otp_challenges')) {
      if (sql.includes('SET attempts')) {
        assert.ok(state.challenge)
        state.challenge.attempts = Number(state.challenge.attempts) + 1
      } else if (sql.includes('SET consumed_at')) {
        state.challenge = undefined
      }
      return l(undefined)
    }
    if (sql.startsWith('INSERT INTO users')) return l(state.admin = { id: actorId, email: args[0], role: 'admin', status: 'active', created_at: time })
    if (sql.startsWith('INSERT INTO sessions')) return l(undefined)
    if (sql === 'SELECT 1') return l({ ok: 1 })
    if (sql === 'SHOW server_version') return l({ server_version: '17.7' })
    if (sql.startsWith('SELECT max(version) AS version')) return l({ version: '0048' })
    return assert.fail(`Unexpected query: ${sql}`)
  }
  t.mock.method(db(), 'query', query)
  t.mock.method(db(), 'connect', async () => ({ query, release() {} }))
  return { state, probe, calls }
}

test('setup claim is consumed once, issues an HttpOnly session, and leaves no plaintext in storage', async t => {
  const { state, calls } = fixture(t)
  process.env.SETUP_CLAIM_REQUIRED = 'true'
  const raw = 'synthetic-claim'
  state.claim = hmacForPurpose(raw, 'setup-session')
  await payload(await post('setup/claim', { code: ' ' }), 400, 'INVALID_INPUT')
  await payload(await post('setup/claim', { code: 'wrong' }), 401, 'SETUP_SESSION_INVALID')
  const res = await post('setup/claim', { code: ` ${raw} ` })
  const data = await payload(res, 200)
  assert.equal(data.claimed, true)
  const cookie = res.cookies.get('muse_setup')
  assert.ok(cookie?.value && cookie.httpOnly && cookie.sameSite === 'lax')
  assert.equal(state.setupSession, hmacForPurpose(cookie.value, 'setup-session'))
  assert.ok(!calls.some(call => call.args.includes(raw) || call.args.includes(cookie.value)))
  await payload(await post('setup/claim', { code: raw }), 401, 'SETUP_SESSION_INVALID')
})

test('setup site, runtime, and template saves return normalized settings and audit state', async t => {
  const { state, calls } = fixture(t)
  await payload(await post('setup/site', { siteName: '' }), 400, 'INVALID_INPUT')
  const site = await payload(await post('setup/site', { siteName: ' Muse ', siteUrl: 'https://muse.test///' }), 200)
  assert.deepEqual([site.siteName, site.siteUrl, site.updatedAt], ['Muse', 'https://muse.test', nowIso])
  await payload(await post('setup/runtime', { maxImageBytes: 12, maxTotalBytes: 10 }), 400, 'INVALID_INPUT')
  const runtime = await payload(await post('setup/runtime', { maxInputs: '8', maxImageBytes: 12, maxTotalBytes: 24 }), 200)
  assert.deepEqual([runtime.maxInputs, runtime.maxImageBytes, runtime.maxTotalBytes], [8, 12, 24])
  await payload(await post('setup/prompt-templates/import', { templates: [] }), 400, 'INVALID_INPUT')
  const templates = await payload(await post('setup/prompt-templates/import', {
    entries: [{ name: 'first', instruction: 'Write a short introduction.' }, { name: 'second', description: ' Next ', content: 'Summarize clearly.' }],
  }), 200)
  assert.deepEqual(templates, { imported: true, setId: templateId, name: 'default', version: 6, entryCount: 2, isActive: true })
  assert.deepEqual(state.entries.map(row => [row.path, row.sort_order]), [['first.md', 0], ['second.md', 1]])
  const read = await payload(await setupConfig(request('setup/config')), 200)
  assert.equal(read.templates.active.id, templateId)
  assert.deepEqual(read.templates.entries.map((row: Record<string, unknown>) => row.description), ['', 'Next'])
  assert.ok(!('instruction' in read.templates.entries[0]))
  assert.equal(state.onboarding.templates_status, 'complete')
  assert.ok(calls.some(call => call.args.includes('setup.templates.import')))
})

test('SMTP verify writes only after successful probe, encrypts password, and supports clear', async t => {
  const { state, calls, probe } = fixture(t)
  await payload(await post('setup/smtp/test', {}), 400, 'SMTP_TEST_FAILED')
  const smtp = { host: 'mail.example.invalid', port: 587, tlsMode: 'starttls', username: 'fixture', password: 'fixture-smtp', fromAddress: 'from@example.invalid' }
  probe.fail = true
  await payload(await post('setup/smtp/test', smtp), 400, 'SMTP_TEST_FAILED')
  assert.ok(!calls.some(call => call.sql.startsWith('UPDATE smtp_settings')))
  probe.fail = false
  const verified = await payload(await post('setup/smtp/test', smtp), 200)
  assert.equal(verified.settings.status, 'verified')
  assert.equal(verified.settings.hasSecret, true)
  assert.ok(!JSON.stringify(verified).includes('fixture-smtp'))
  assert.equal(decryptForPurpose(String(state.smtp?.password_encrypted), 'smtp-credentials', String(state.smtp?.encryption_key_id)), smtp.password)
  assert.equal(state.onboarding.smtp_status, 'complete')
  assert.equal(probe.close, 2)
  const cleared = await payload(await post('setup/smtp', { password: null }), 200)
  assert.equal(cleared.hasSecret, false)
  assert.equal(state.smtp?.password_encrypted, null)
  assert.equal(state.onboarding.smtp_status, 'pending')
  state.failWrite = /^UPDATE smtp_settings/
  await payload(await post('setup/smtp', smtp), 500, 'INTERNAL_ERROR')
  await payload(await post('setup/smtp/test', smtp), 500, 'INTERNAL_ERROR')
})

test('local storage probe checks real writability and persists verified state only on success', async t => {
  const { state, calls } = fixture(t)
  const root = await mkdtemp(join(tmpdir(), 'muse-setup-storage-'))
  t.after(() => rm(root, { recursive: true, force: true }))
  await payload(await post('setup/storage/test', { driver: 'local', localRoot: 'relative' }), 400, 'INVALID_INPUT')
  const notDirectory = join(root, 'file')
  await writeFile(notDirectory, 'fixture')
  const denied = await post('setup/storage/test', { driver: 'local', localRoot: notDirectory })
  assert.equal(denied.status, 400, await denied.text())
  assert.ok(!calls.some(call => call.sql.startsWith('UPDATE object_storage_settings')))
  const saved = await payload(await post('setup/storage', { driver: 'local', localRoot: root }), 200)
  assert.equal(saved.driver, 'local')
  assert.equal(saved.status, 'configured')
  const verified = await payload(await post('setup/storage/test', { driver: 'local', localRoot: root }), 200)
  assert.equal(verified.settings.status, 'verified')
  assert.equal(state.onboarding.storage_status, 'complete')
  assert.deepEqual(await readdir(join(root, 'setup-tests')), [])
  state.failWrite = /^INSERT INTO audit_logs/
  await payload(await post('setup/storage', { driver: 'local', localRoot: root }), 500, 'INTERNAL_ERROR')
  await payload(await post('setup/storage/test', { driver: 'local', localRoot: root }), 500, 'INTERNAL_ERROR')
})

test('administrator setup only stores OTP and session digests, consumes valid challenge, and closes setup', async t => {
  const { state, calls, probe } = fixture(t)
  await payload(await post('setup/smtp', { host: 'mail.example.invalid', port: 587, tlsMode: 'starttls' }), 200)
  await payload(await post('setup/admin/request', { email: 'bad' }), 400, 'INVALID_INPUT')
  await payload(await post('setup/admin/verify', { email: 'bad', code: '123456' }), 400, 'INVALID_OTP')
  const email = 'owner@example.invalid'
  probe.sendFails = true
  await payload(await post('setup/admin/request', { email }), 503, 'EMAIL_DELIVERY_FAILED')
  probe.sendFails = false
  await payload(await post('setup/admin/request', { email: email.toUpperCase() }), 200)
  const code = probe.mail.at(-1)?.text.match(/\d{6}/)?.[0]
  assert.ok(code)
  assert.equal(probe.mail.at(-1)?.to, email)
  assert.equal(state.challenge?.code_hash, hashOtp(email, code))
  const wrong = code === '111111' ? '111112' : '111111'
  await payload(await post('setup/admin/verify', { email, code: wrong }), 401, 'INVALID_OTP')
  assert.equal(state.challenge?.attempts, 1)
  const verified = await post('setup/admin/verify', { email, code })
  assert.equal((await payload(verified, 200)).user.role, 'admin')
  const session = verified.cookies.get('muse_session')
  assert.ok(session?.value && session.httpOnly)
  assert.equal(calls.find(call => call.sql.startsWith('INSERT INTO sessions'))?.args[1], hashToken(session.value))
  assert.ok(!calls.some(call => call.args.includes(code) || call.args.includes(session.value)))
  assert.equal(state.challenge, undefined)
  await payload(await post('setup/admin/request', { email }), 409, 'SETUP_ALREADY_COMPLETE')
  await payload(await post('setup/admin/verify', { email, code }), 409, 'SETUP_ALREADY_COMPLETE')
})

test('setup completion refuses pending sections, sweeps sessions, and hides bootstrap diagnostics after completion', async t => {
  const { state, calls } = fixture(t)
  await payload(await post('setup/complete'), 409, 'SETUP_INCOMPLETE')
  const startup = await payload(await setupStatus(), 200)
  assert.equal(startup.setupComplete, false)
  assert.equal(startup.bootstrap.checks.find((item: { key: string }) => item.key === 'database').status, 'ok')
  const token = 'synthetic-setup-session'
  state.setupSession = hmacForPurpose(token, 'setup-session')
  state.admin = { id: actorId }
  for (const key of REQUIRED_COMPLETION_SECTIONS) state.onboarding[`${key}_status`] = 'complete'
  const completed = await post('setup/complete', undefined, token)
  assert.equal((await payload(completed, 200)).completedAt, nowIso)
  assert.equal(completed.cookies.get('muse_setup')?.value, '')
  assert.equal(calls.filter(call => call.sql.startsWith('UPDATE setup_sessions')).length, 2)
  const status = await payload(await setupStatus(), 200)
  assert.equal(status.setupComplete, true)
  assert.equal(status.bootstrap, null)
  await payload(await setupConfig(request('setup/config', undefined, token)), 401, 'SETUP_SESSION_INVALID')
})

test('database setup probe uses fixed queries and returns sanitized connectivity, never credentials', async t => {
  const { state, calls } = fixture(t)
  const connected = await payload(await post('setup/database/test'), 200)
  assert.equal(connected.ok, true)
  assert.equal(connected.serverVersion, '17.7')
  assert.equal(connected.schemaVersion, '0048')
  assert.ok(!JSON.stringify(connected).includes('fixture:fixture'))
  state.failWrite = /^SELECT 1$/
  const unavailable = await payload(await post('setup/database/test'), 200)
  assert.equal(unavailable.ok, false)
  assert.equal(unavailable.errorCode, 'DATABASE_UNREACHABLE')
  assert.equal(calls.filter(item => item.sql === 'SHOW server_version').length, 1)
  assert.equal(await handleSetupPost(request('not-setup'), 'not-setup'), null)
})
