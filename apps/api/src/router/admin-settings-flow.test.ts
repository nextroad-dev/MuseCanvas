import assert from 'node:assert/strict'
import test, { type TestContext } from 'node:test'
import { db } from '@musecanvas/database'
import { decryptForPurpose } from '@musecanvas/providers'
import { NextRequest } from 'next/server'
import { decryptOAuthSecret, hashToken } from '../auth/security'
import { invalidateRuntimeSettings } from '../modules/settings/runtime'
import { dispatchDelete, dispatchGet, dispatchPatch, dispatchPost } from './pipeline'

const now = new Date('2026-01-01T00:00:00Z')
const admin = '00000000-0000-4000-8000-000000000020'
const member = '00000000-0000-4000-8000-000000000021'
const model = '00000000-0000-4000-8000-000000000022'
const invite = '00000000-0000-4000-8000-000000000023'
const malformed = '00000000-0000-4000-8000-000000000024'
const dispatch = { GET: dispatchGet, POST: dispatchPost, PATCH: dispatchPatch, DELETE: dispatchDelete }
function call(method: keyof typeof dispatch, path: string, token?: string, value?: unknown) {
  const headers: Record<string, string> = { origin: 'https://muse.test', host: 'muse.test' }
  if (token) headers.cookie = `muse_session=${token}`
  if (value !== undefined) headers['content-type'] = 'application/json'
  return dispatch[method](new NextRequest(`https://muse.test/api/${path}`, { method, headers, body: value === undefined ? undefined : JSON.stringify(value) }), path)
}
async function response(work: Promise<Response>, status: number, code?: string) {
  const res = await work
  const value = await res.json()
  assert.equal(res.status, status, JSON.stringify(value))
  if (code) assert.equal(value.error.code, code)
  else assert.equal(value.success, true)
  return value.data
}
interface Invitation { id: string; consumed_at: Date | null; revoked_at: Date | null; created_at: Date; code_encrypted: string; code_hash?: string }
interface OAuthRow { provider: string; client_id?: unknown; client_secret_encrypted?: unknown; encryption_key_id?: unknown; enabled?: unknown }

function fixture(t: TestContext) {
  const values = {
    APP_MASTER_KEY: '0123456789abcdef'.repeat(4),
    OAUTH_GITHUB_CLIENT_ID: 'legacy-github-id', OAUTH_GITHUB_CLIENT_SECRET: 'legacy-github-secret',
    OAUTH_GOOGLE_CLIENT_ID: '', OAUTH_GOOGLE_CLIENT_SECRET: '', OAUTH_REDIRECT_BASE_URL: 'https://legacy.test',
  }
  const env = Object.keys(values).map(k => [k, process.env[k]] as const)
  Object.assign(process.env, values)
  const token = hashToken('admin'), regular = hashToken('member')
  invalidateRuntimeSettings()
  t.after(() => {
    for (const [k, v] of env) {
      if (v === undefined) delete process.env[k]
      else process.env[k] = v
    }
    invalidateRuntimeSettings()
  })
  const audit: unknown[][] = []
  const oauth = new Map<string, OAuthRow>()
  const inv = new Map<string, Invitation>()
  const state = {
    mode: 'open', pin: null as string | null, enabled: false, readFinal: false, validModel: false,
    timeout: 0, pingFails: false, onboarding: 'pending', setupReadFails: false,
  }
  const trace: { sql: string; args: unknown[] }[] = []
  async function query(raw: string, args: unknown[] = []) {
    const sql = raw.replace(/\s+/g, ' ').trim()
    trace.push({ sql, args })
    if (sql.includes('FROM sessions s JOIN users')) {
      const candidates = args[0]
      assert.ok(Array.isArray(candidates))
      const isAdmin = candidates.includes(token)
      if (!isAdmin && !candidates.includes(regular)) return { rows: [] }
      return { rows: [{ session_token_hash: isAdmin ? token : regular, id: isAdmin ? admin : member, email: 'fixture@example.invalid', status: 'active', role: isAdmin ? 'admin' : 'user', created_at: now }] }
    }
    if (sql === 'BEGIN' || sql === 'COMMIT' || sql === 'ROLLBACK') return { rows: [] }
    if (sql.startsWith('INSERT INTO audit_logs')) { audit.push(args); return { rows: [] } }
    if (sql === 'SELECT 1') {
      if (state.pingFails) throw new Error('synthetic driver detail')
      return { rows: [{ ok: 1 }] }
    }
    if (sql.startsWith('SELECT * FROM onboarding_state')) {
      if (state.setupReadFails) throw new Error('missing onboarding table')
      return { rows: [{ status: state.onboarding, updated_at: now, completed_at: state.onboarding === 'complete' ? now : null, config_revision: 1 }] }
    }
    if (sql.startsWith('SELECT config_revision')) return { rows: [{ config_revision: 1 }] }
    if (sql.startsWith('SELECT * FROM app_settings')) return { rows: [{ site_name: 'Test', site_url: 'https://muse.test', revision: 1, updated_at: now }] }
    if (sql.startsWith('SELECT * FROM smtp_settings') || sql.startsWith('SELECT * FROM object_storage_settings') || sql.startsWith('SELECT * FROM runtime_settings')) return { rows: [] }
    if (sql.startsWith('SELECT mode FROM registration_settings')) return { rows: [{ mode: state.mode }] }
    if (sql.startsWith('UPDATE registration_settings')) {
      assert.equal(args[1], admin)
      state.mode = String(args[0])
      return { rows: [] }
    }
    if (sql.startsWith('SELECT * FROM prompt_optimization_settings')) return { rows: [{ enabled: state.enabled, allow_user_read_final_prompt: state.readFinal, language_model_config_id: state.pin, timeout_ms: state.timeout || null }] }
    if (sql.startsWith('SELECT m.id FROM model_configs')) return { rows: state.validModel && args[0] === model ? [{ id: model }] : [] }
    if (sql.startsWith('UPDATE prompt_optimization_settings')) {
      const [enabled, readFinal, pin, timeout, updatedBy] = args
      assert.equal(updatedBy, admin)
      Object.assign(state, { enabled, readFinal, pin, timeout })
      return { rows: [{ enabled, allow_user_read_final_prompt: readFinal, language_model_config_id: pin, timeout_ms: timeout, updated_at: now }] }
    }
    if (sql.startsWith('INSERT INTO invitations')) {
      assert.equal(args[2], admin)
      inv.set(invite, { id: invite, consumed_at: null, revoked_at: null, created_at: now, code_hash: String(args[0]), code_encrypted: String(args[1]) })
      return { rows: [{ id: invite, created_at: now }] }
    }
    if (sql.startsWith('SELECT id,consumed_at,revoked_at')) return { rows: [...inv.values()], rowCount: inv.size }
    if (sql.startsWith('UPDATE invitations')) {
      const row = inv.get(String(args[0]))
      if (!row || row.consumed_at || row.revoked_at) return { rows: [] }
      row.revoked_at = now
      return { rows: [{ id: row.id }] }
    }
    if (sql.startsWith('SELECT provider,client_id,client_secret_encrypted')) {
      const row = oauth.get(String(args[0]))
      return { rows: row ? [row] : [] }
    }
    if (sql.startsWith('INSERT INTO oauth_provider_settings')) {
      const [provider, clientId, secret, key, enabled, updatedBy] = args
      assert.equal(updatedBy, admin)
      const old = oauth.get(String(provider))
      const row = { provider: String(provider), client_id: clientId ?? old?.client_id, client_secret_encrypted: secret ?? old?.client_secret_encrypted, encryption_key_id: key ?? old?.encryption_key_id, enabled: enabled ?? old?.enabled ?? false }
      oauth.set(row.provider, row)
      return { rows: [row] }
    }
    return assert.fail(`Unexpected query: ${sql}`)
  }
  t.mock.method(db(), 'query', query)
  t.mock.method(db(), 'connect', async () => ({ query, release() {} }))
  return { state, trace, audit, inv, oauth }
}

test('readiness fails closed on critical dependencies but tolerates a missing onboarding state', async t => {
  const { state, trace } = fixture(t)
  assert.deepEqual(await response(call('GET', 'health/ready'), 200), { status: 'ready', setupComplete: false })
  state.onboarding = 'complete'
  assert.equal((await response(call('GET', 'health/ready'), 200)).setupComplete, true)
  state.setupReadFails = true
  assert.equal((await response(call('GET', 'health/ready'), 200)).setupComplete, false)
  state.pingFails = true
  await response(call('GET', 'health/ready'), 503, 'DEPENDENCY_UNAVAILABLE')
  state.pingFails = false
  delete process.env.APP_MASTER_KEY
  await response(call('GET', 'health/ready'), 503, 'DEPENDENCY_UNAVAILABLE')
  assert.equal(trace.filter(call => call.sql.startsWith('SELECT * FROM onboarding_state')).length, 3)
})

test('session and registration surface an authenticated actor, but only admins can set registration', async t => {
  const { audit } = fixture(t)
  await response(call('GET', 'session'), 401, 'UNAUTHORIZED')
  assert.equal((await response(call('GET', 'session', 'member'), 200)).user.id, member)
  assert.deepEqual(await response(call('GET', 'registration'), 200), { requiresInvitation: false })
  await response(call('PATCH', 'admin/registration', 'member', { requiresInvitation: true }), 403, 'FORBIDDEN')
  await response(call('PATCH', 'admin/registration', 'admin', { requiresInvitation: 'true' }), 400, 'INVALID_INPUT')
  assert.deepEqual(await response(call('PATCH', 'admin/registration', 'admin', { requiresInvitation: true }), 200), { requiresInvitation: true })
  for (const path of ['registration', 'admin/registration']) {
    assert.deepEqual(await response(call('GET', path, 'admin'), 200), { requiresInvitation: true })
  }
  assert.deepEqual(audit[0], [admin, 'registration.update', 'registration', 'singleton', { requiresInvitation: true }])
})

test('prompt optimization requires an enabled configured language model, and timeout remains fixed', async t => {
  const { state, audit } = fixture(t)
  const route = 'admin/prompt-optimization-settings'
  const old = await response(call('GET', route, 'admin'), 200)
  assert.deepEqual([old.timeoutMs, old.enabled, old.languageModelConfigId], [600_000, false, null])
  for (const invalid of [{ maxOutputChars: 4 }, { timeoutMs: 100 }, { enabled: 1 }, { allowUserReadFinalPrompt: 'yes' }, { languageModelConfigId: 'not-valid' }]) {
    await response(call('PATCH', route, 'admin', invalid), 400, 'INVALID_INPUT')
  }
  await response(call('PATCH', route, 'admin', { enabled: true }), 400, 'PROMPT_MODEL_NOT_CONFIGURED')
  await response(call('PATCH', route, 'admin', { enabled: true, languageModelConfigId: model }), 400, 'LANGUAGE_MODEL_CONFIG_INVALID')
  assert.equal(audit.length, 0)
  state.validModel = true
  const saved = await response(call('PATCH', route, 'admin', { enabled: true, allowUserReadFinalPrompt: true, languageModelConfigId: model }), 200)
  assert.deepEqual([saved.enabled, saved.allowUserReadFinalPrompt, saved.languageModelConfigId, saved.timeoutMs], [true, true, model, 600_000])
  const paused = await response(call('PATCH', route, 'admin', { enabled: false }), 200)
  assert.deepEqual([paused.enabled, paused.allowUserReadFinalPrompt, paused.languageModelConfigId], [false, true, model])
  assert.equal(audit.length, 2)
})

test('administrative invitation creation stores a digest plus encrypted display copy and revocation is terminal', async t => {
  const { audit, trace, inv } = fixture(t)
  await response(call('GET', 'admin/invitations', 'member'), 403, 'FORBIDDEN')
  const created = await response(call('POST', 'admin/invitations', 'admin'), 200)
  const row = inv.get(invite)!
  assert.equal(row.code_hash, hashToken(created.code))
  assert.equal(decryptForPurpose(row.code_encrypted, 'invitation-codes'), created.code)
  assert.ok(!JSON.stringify(trace).includes(created.code))
  inv.set(malformed, { id: malformed, code_encrypted: 'unreadable', revoked_at: null, consumed_at: now, created_at: now })
  const items = (await response(call('GET', 'admin/invitations', 'admin'), 200)).items
  assert.equal(items[0].code, created.code)
  assert.equal(items[1].code, undefined)
  assert.equal(items[1].used, true)
  await response(call('DELETE', 'admin/invitations/not-valid', 'admin'), 404, 'NOT_FOUND')
  await response(call('DELETE', `admin/invitations/${malformed}`, 'admin'), 404, 'NOT_FOUND')
  await response(call('DELETE', `admin/invitations/${invite}`, 'admin'), 200)
  assert.equal((await response(call('GET', 'admin/invitations', 'admin'), 200)).items[0].revoked, true)
  await response(call('DELETE', `admin/invitations/${invite}`, 'admin'), 404, 'NOT_FOUND')
  assert.deepEqual(audit.map(entry => entry[1]), ['invitation.create', 'invitation.revoke'])
})

test('OAuth setup uses database precedence and never echoes stored or submitted client secrets', async t => {
  const { oauth, trace } = fixture(t)
  const providerPath = 'admin/oauth-providers/github'
  const initial = await response(call('GET', 'auth/oauth/providers'), 200)
  assert.deepEqual(initial.providers.map((x: { provider: string; enabled: boolean }) => [x.provider, x.enabled]), [['github', true], ['google', false]])
  const secret = 'synthetic-oauth-secret'
  await response(call('PATCH', providerPath, 'member', { clientSecret: secret }), 403, 'FORBIDDEN')
  await response(call('PATCH', providerPath, 'admin', { clientId: 'x'.repeat(301) }), 400, 'INVALID_INPUT')
  await response(call('PATCH', providerPath, 'admin', { clientSecret: 'x'.repeat(1001) }), 400, 'INVALID_INPUT')
  const data = await response(call('PATCH', providerPath, 'admin', { clientId: ' db-id ', clientSecret: secret, enabled: true }), 200)
  assert.deepEqual([data.source, data.clientId, data.hasClientSecret, data.redirectUri], ['database', 'db-id', true, 'https://muse.test/api/auth/oauth/github/callback'])
  const row = oauth.get('github')!
  assert.equal(decryptOAuthSecret(String(row.client_secret_encrypted), String(row.encryption_key_id)), secret)
  assert.ok(!JSON.stringify({ data, trace }).includes(secret))
  const result = await response(call('GET', 'admin/oauth-providers', 'admin'), 200)
  assert.equal(result[0].source, 'database')
  assert.equal(result[0].hasClientSecret, true)
  assert.ok(!JSON.stringify(result).includes(secret))
  const disabled = await response(call('PATCH', providerPath, 'admin', { enabled: false }), 200)
  assert.equal(disabled.enabled, false)
  assert.equal(disabled.hasClientSecret, true)
  assert.equal((await response(call('GET', 'auth/oauth/providers'), 200)).providers[0].enabled, false)
  oauth.set('github', { ...row, client_secret_encrypted: 'unreadable' })
  const fallback = await response(call('GET', 'admin/oauth-providers', 'admin'), 200)
  assert.equal(fallback[0].source, 'environment')
})
