import assert from 'node:assert/strict'
import test from 'node:test'
import type pg from 'pg'
import {
  bumpConfigRevision,
  createSetupSession,
  getActivePromptTemplateSet,
  getOnboardingState,
  getRuntimeSettings,
  getSiteSettings,
  getSmtpSettings,
  getStorageSettings,
  getValidSetupSession,
  installSetupClaim,
  listPromptTemplateEntries,
  tryCompleteOnboarding,
  verifyAndConsumeSetupClaim,
  type OnboardingStateRow,
  type RuntimeSettingsRow,
  type SiteSettingsRow,
  type SmtpSettingsRow,
  type StorageSettingsRow,
} from './onboarding'

type QueryStep = { query: RegExp; parameters?: unknown[]; rows: readonly object[] }

function scripting(steps: readonly QueryStep[]) {
  let cursor = 0
  const client = {
    query: async (sql: string, parameters: unknown[] = []) => {
      const step = steps[cursor++]
      assert.ok(step, 'unexpected repository query: ' + sql)
      assert.match(sql.replace(/\s+/g, ' ').trim(), step.query)
      assert.deepEqual(parameters, step.parameters ?? [])
      return { rows: step.rows }
    },
  } as unknown as pg.PoolClient
  return { client, done: () => assert.equal(cursor, steps.length, 'all expected queries ran') }
}

const updated = new Date('2026-12-06T02:00:00.000Z')
const expires = new Date('2026-12-06T02:30:00.000Z')
const updatedAt = updated.toISOString()
const healthy: OnboardingStateRow = {
  status: 'pending', bootstrap_status: 'complete', site_status: 'complete',
  smtp_status: 'complete', admin_status: 'complete', storage_status: 'complete',
  providers_status: 'pending', models_status: 'pending', oauth_status: 'pending',
  templates_status: 'pending', runtime_status: 'complete', config_revision: 12,
  completed_at: null, claim_token_hash: null, claim_expires_at: null, claim_attempts: 0,
  claim_consumed_at: null, updated_at: updated,
}

test('onboarding read reports completed sections but never includes claim hashes', async () => {
  const { client, done } = scripting([
    { query: /^SELECT \* FROM onboarding_state WHERE singleton = true$/, rows: [] },
    { query: /^SELECT \* FROM onboarding_state WHERE singleton = true$/, rows: [{
      ...healthy, claim_token_hash: 'opaque-claim-hash', claim_expires_at: expires, claim_attempts: 2,
    }] },
  ])
  assert.equal(await getOnboardingState(client), null)
  const state = await getOnboardingState(client)
  assert.ok(state)
  assert.deepEqual(state.sections.smtp, { status: 'complete', updatedAt })
  assert.deepEqual(state.sections.templates, { status: 'pending', updatedAt })
  assert.equal(state.hasClaim, true)
  assert.equal(state.claimAttempts, 2)
  assert.equal(state.claimExpiresAt, expires.toISOString())
  assert.equal(Object.values(state).includes('opaque-claim-hash'), false)
  done()
})

test('onboarding completion requires required sections plus an active admin, but not optional sections', async () => {
  const lock = /^SELECT \* FROM onboarding_state WHERE singleton = true FOR UPDATE$/
  const activeAdmin = /^SELECT 1 FROM users WHERE role = 'admin' AND status = 'active' AND deleted_at IS NULL LIMIT 1$/
  const complete = /^UPDATE onboarding_state SET status = 'complete', completed_at = COALESCE\(completed_at, now\(\)\), updated_at = now\(\) WHERE singleton = true AND status = 'pending' RETURNING \*$/
  const finished = { ...healthy, status: 'complete', completed_at: updated }
  const { client, done } = scripting([
    { query: lock, rows: [] },
    { query: lock, rows: [{ ...healthy, smtp_status: 'pending' }] },
    { query: lock, rows: [healthy] },
    { query: activeAdmin, rows: [] },
    { query: lock, rows: [healthy] },
    { query: activeAdmin, rows: [{ '?column?': 1 }] },
    { query: complete, rows: [finished] },
    { query: lock, rows: [finished] },
  ])

  await assert.rejects(tryCompleteOnboarding(client), /ONBOARDING_STATE_MISSING/)
  assert.equal((await tryCompleteOnboarding(client)).completed, false)
  assert.equal((await tryCompleteOnboarding(client)).completed, false)
  const first = await tryCompleteOnboarding(client)
  assert.equal(first.completed, true)
  assert.equal(first.state.status, 'complete')
  assert.equal(first.state.completedAt, updatedAt)
  assert.equal(first.state.sections.models.status, 'pending')
  assert.deepEqual(await tryCompleteOnboarding(client), first, 'complete onboarding is not reopened')
  done()
})

test('installing a claim resets attempts and tracks expiry, and missing state fails explicitly', async () => {
  const install = /^UPDATE onboarding_state SET claim_token_hash = \$1, claim_expires_at = now\(\) \+ \(\$2 \* interval '1 second'\), claim_attempts = 0, claim_consumed_at = NULL,/
  const input = { tokenHash: 'synthetic-hash', expiresInSeconds: 1800 }
  const { client, done } = scripting([
    { query: install, parameters: [input.tokenHash, 1800, 'fixture-admin'], rows: [{
      ...healthy, claim_token_hash: input.tokenHash, claim_expires_at: expires,
    }] },
    { query: install, parameters: [input.tokenHash, 1800, null], rows: [] },
  ])
  const state = await installSetupClaim(client, input, 'fixture-admin')
  assert.equal(state.hasClaim, true)
  assert.equal(state.claimAttempts, 0)
  assert.equal(state.claimConsumedAt, null)
  assert.equal(state.claimExpiresAt, expires.toISOString())
  await assert.rejects(installSetupClaim(client, input), /ONBOARDING_STATE_MISSING/)
  done()
})

test('setup session receipts preserve expiry, and lookups require live unconsumed hashed sessions', async () => {
  const session = {
    id: 'setup-session', token_hash: 'opaque-session-hash', expires_at: expires,
    consumed_at: null, created_at: updated,
  }
  const get = /^SELECT \* FROM setup_sessions WHERE token_hash = \$1 AND consumed_at IS NULL AND expires_at > now\(\)$/
  const { client, done } = scripting([
    { query: /^INSERT INTO setup_sessions\(token_hash, expires_at\) VALUES\(\$1, now\(\) \+ \(\$2 \* interval '1 second'\)\) RETURNING \*$/,
      parameters: [session.token_hash, 1800], rows: [session] },
    { query: get, parameters: [session.token_hash], rows: [session] },
    { query: get, parameters: [session.token_hash], rows: [] },
  ])
  const saved = await createSetupSession(client, { tokenHash: session.token_hash, expiresInSeconds: 1800 })
  assert.deepEqual(saved, {
    id: session.id, tokenHash: session.token_hash, expiresAt: expires.toISOString(), consumedAt: null, createdAt: updatedAt,
  })
  assert.deepEqual(await getValidSetupSession(client, session.token_hash), saved)
  assert.equal(await getValidSetupSession(client, session.token_hash), null)
  done()
})

test('current configuration exposes mapped singleton settings, or null for missing rows', async () => {
  const site: SiteSettingsRow = { site_name: 'Muse', site_url: null, revision: 3, updated_at: updated }
  const smtp: SmtpSettingsRow = {
    host: 'smtp.example.test', port: 587, tls_mode: 'starttls', username: 'newsletter',
    from_address: 'newsletter@example.test', from_name: 'Muse', password_encrypted: 'opaque',
    password_fingerprint: 'fingerprint', encryption_key_id: 'key-1', status: 'verified', revision: 4, updated_at: updated,
  }
  const storage: StorageSettingsRow = {
    endpoint: 'https://bucket.example.test', public_endpoint: null, region: 'us-east-1', bucket: 'test',
    access_key_id: 'fake-id', secret_encrypted: null, secret_fingerprint: null, encryption_key_id: null,
    signed_url_ttl_seconds: 600, status: 'configured', revision: 5, updated_at: updated,
  }
  const runtime: RuntimeSettingsRow = {
    upload_ttl_seconds: 1200, signed_url_ttl_seconds: 300, max_image_bytes: 1000, max_total_bytes: 4000,
    max_inputs: 4, provider_timeout_ms: 5000, max_output_bytes: 2000, job_lease_ms: 15000,
    revision: 6, updated_at: updated,
  }
  const { client, done } = scripting([
    ...[ ['app_settings', site], ['smtp_settings', smtp], ['object_storage_settings', storage], ['runtime_settings', runtime] ]
      .flatMap(([table, row]) => {
        assert.ok(row && typeof row !== 'string')
        const query = new RegExp(`^SELECT \\* FROM ${table} WHERE singleton = true$`)
        return [{ query, rows: [] }, { query, rows: [row] }]
      }),
    { query: /^UPDATE onboarding_state SET config_revision = config_revision \+ 1, updated_at = now\(\) WHERE singleton = true RETURNING config_revision$/, rows: [{ config_revision: '18' }] },
  ])
  assert.equal(await getSiteSettings(client), null)
  assert.deepEqual(await getSiteSettings(client), { siteName: 'Muse', siteUrl: null, revision: 3, updatedAt })
  assert.equal(await getSmtpSettings(client), null)
  const smtpResult = await getSmtpSettings(client)
  assert.equal(smtpResult?.hasSecret, true)
  assert.equal(smtpResult?.passwordCiphertext, 'opaque')
  assert.equal(smtpResult?.tlsMode, 'starttls')
  assert.equal(await getStorageSettings(client), null)
  const storageResult = await getStorageSettings(client)
  assert.equal(storageResult?.driver, 's3')
  assert.equal(storageResult?.localRoot, null)
  assert.equal(storageResult?.hasSecret, false)
  assert.equal(storageResult?.signedUrlTtlSeconds, 600)
  assert.equal(await getRuntimeSettings(client), null)
  const runtimeResult = await getRuntimeSettings(client)
  assert.equal(runtimeResult?.jobLeaseMs, 15000)
  assert.equal(runtimeResult?.maxImageBytes, 1000)
  assert.equal(runtimeResult?.updatedAt, updatedAt)
  assert.equal(await bumpConfigRevision(client), 18)
  done()
})

test('active template reads prefer newest versions and return entries in stable order', async () => {
  const template = {
    id: 'templates-v2', name: 'Daily', version: '2', is_active: true, index_path: null,
    entry_count: '1', content_digest: 'test-digest', created_by: null, created_at: updated, updated_at: updated,
  }
  const entry = {
    id: 'entry-a', set_id: template.id, name: 'Portrait', description: 'A fixture', path: 'portrait.md',
    content_sha256: null, instruction: 'Use daylight', sort_order: '3', created_at: updated,
  }
  const active = /^SELECT \* FROM prompt_template_sets WHERE is_active = true ORDER BY version DESC LIMIT 1$/
  const { client, done } = scripting([
    { query: active, rows: [] },
    { query: active, rows: [template] },
    { query: /^SELECT \* FROM prompt_template_entries WHERE set_id = \$1 ORDER BY sort_order ASC, name ASC$/,
      parameters: [template.id], rows: [entry] },
  ])
  assert.equal(await getActivePromptTemplateSet(client), null)
  const current = await getActivePromptTemplateSet(client)
  assert.equal(current?.version, 2)
  assert.equal(current?.entryCount, 1)
  assert.equal(current?.createdAt, updatedAt)
  assert.deepEqual(await listPromptTemplateEntries(client, template.id), [{
    id: entry.id, setId: template.id, name: entry.name, description: entry.description, path: entry.path,
    contentSha256: null, instruction: entry.instruction, sortOrder: 3, createdAt: updatedAt,
  }])
  done()
})

test('setup claims transition to consumed on a successful match and count an unsuccessful attempt', async () => {
  const consume = /UPDATE onboarding_state SET claim_consumed_at = now\(\).*claim_token_hash = \$1.*claim_expires_at > now\(\).*claim_attempts < \$2 RETURNING \*/
  const { client, done } = scripting([
    { query: consume, parameters: ['unmatched-hash', 3], rows: [] },
    { query: /UPDATE onboarding_state SET claim_attempts = claim_attempts \+ 1.*claim_consumed_at IS NULL AND claim_expires_at > now\(\)/, rows: [] },
    { query: consume, parameters: ['fixture-hash', 5], rows: [{
      ...healthy, claim_token_hash: 'fixture-hash', claim_expires_at: expires, claim_consumed_at: updated,
    }] },
  ])
  assert.equal(await verifyAndConsumeSetupClaim(client, 'unmatched-hash', 3), null)
  const consumed = await verifyAndConsumeSetupClaim(client, 'fixture-hash')
  assert.equal(consumed?.claimConsumedAt, updatedAt)
  assert.equal(consumed?.hasClaim, false)
  done()
})
