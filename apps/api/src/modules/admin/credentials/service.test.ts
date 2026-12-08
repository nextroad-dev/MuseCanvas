import assert from 'node:assert/strict'
import test, { type TestContext } from 'node:test'
import { db } from '@musecanvas/database'
import { createProviderCredential, deleteProviderCredential, updateProviderCredential } from './service'

const id = '00000000-0000-4000-8000-000000000009'
const actor = { id: '00000000-0000-4000-8000-000000000010' }
const secret = 'synthetic-key-first'
const rotated = 'synthetic-key-rotated'
const now = new Date('2026-01-01T00:00:00Z')
const writeVersion = '1767225600.000001'
const input = { displayName: ' Fixture ', providerId: 'openai', pluginId: 'openai-image', pluginVersion: '1.1.0', secret, enabled: true }

type Row = Record<string, unknown>
function fixture(t: TestContext) {
  const key = process.env.APP_MASTER_KEY
  process.env.APP_MASTER_KEY = '0123456789abcdef'.repeat(4)
  t.after(() => {
    if (key === undefined) delete process.env.APP_MASTER_KEY
    else process.env.APP_MASTER_KEY = key
  })
  t.mock.method(console, 'error', () => {})
  const state = { row: undefined as Row | undefined, used: false, race: undefined as 'missing' | 'conflict' | undefined }
  const calls: { sql: string; args: unknown[] }[] = []
  async function query(raw: string, args: unknown[] = []) {
    const sql = raw.replace(/\s+/g, ' ').trim()
    calls.push({ sql, args })
    if (sql === 'BEGIN' || sql === 'ROLLBACK' || sql === 'COMMIT' || sql.startsWith('INSERT INTO audit_logs')) return { rows: [] }
    if (sql.startsWith('INSERT INTO provider_credentials')) {
      const [display_name, provider_id, schema_id, schema_version, base_url, payload_encrypted, encryption_key_id, configured, enabled] = args
      state.row = {
        id, display_name, provider_id, schema_id, schema_version, base_url, payload_encrypted, encryption_key_id,
        configured_fields: JSON.parse(String(configured)), enabled, updated_at: now, write_version: writeVersion, api_key_encrypted: null,
        last_test_status: 'success', last_tested_at: now,
      }
      return { rows: [state.row] }
    }
    if (sql.startsWith('SELECT *,extract(epoch')) return { rows: state.row ? [{ ...state.row }] : [] }
    if (sql.startsWith('SELECT 1 FROM provider_credentials')) return { rows: state.race === 'conflict' ? [{ id }] : [] }
    if (sql.startsWith('SELECT id FROM model_configs')) return { rows: state.used ? [{ id }] : [] }
    if (sql.startsWith('UPDATE provider_credentials SET display_name')) {
      assert.ok(state.row)
      assert.deepEqual(args.slice(12), [state.row.write_version, args[13], state.row.payload_encrypted, state.row.encryption_key_id, state.row.api_key_encrypted])
      assert.ok(sql.includes('IS NOT DISTINCT FROM'), 'plaintext/key rotation is guarded optimistically')
      if (state.race) return { rows: [] }
      const [targetId, name, enabled, version, rotates, provider, schema, base, ciphertext, keyId, configured] = args
      assert.equal(targetId, id)
      state.row.display_name = name ?? state.row.display_name
      state.row.enabled = enabled ?? state.row.enabled
      state.row.schema_version = version ?? state.row.schema_version
      if (rotates) Object.assign(state.row, { provider_id: provider, schema_id: schema, base_url: base, payload_encrypted: ciphertext, encryption_key_id: keyId, configured_fields: JSON.parse(String(configured)) })
      if (args[13]) Object.assign(state.row, { last_test_status: state.row.test_requested_at ? 'pending' : 'not_tested', last_tested_at: null })
      return { rows: [state.row] }
    }
    if (sql.startsWith('UPDATE provider_credentials SET deleted_at')) {
      const row = state.row
      state.row = undefined
      return { rows: row ? [row] : [] }
    }
    return assert.fail(`Unexpected query: ${sql}`)
  }
  t.mock.method(db(), 'query', query)
  t.mock.method(db(), 'connect', async () => ({ query, release() {} }))
  return { state, calls }
}

async function result(response: Response, status: number, code?: string) {
  const value = await response.json()
  assert.equal(response.status, status, JSON.stringify(value))
  if (code) assert.equal(value.error.code, code)
  else assert.equal(value.success, true)
  return value.data
}

test('credential create validates then stores only encrypted payload and display metadata', async t => {
  const { calls, state } = fixture(t)
  for (const invalid of [{ ...input, displayName: '' }, { ...input, displayName: undefined }, { ...input, secret: undefined }, { ...input, providerId: 'anthropic' }]) {
    await result(await createProviderCredential(actor, invalid), 400, 'INVALID_INPUT')
  }
  assert.equal(calls.length, 0)
  delete process.env.APP_MASTER_KEY
  await result(await createProviderCredential(actor, input), 500, 'CREDENTIAL_ENCRYPT_FAILED')
  assert.equal(calls.length, 0)
  process.env.APP_MASTER_KEY = '0123456789abcdef'.repeat(4)
  const dto = await result(await createProviderCredential(actor, input), 200)
  assert.equal(dto.displayName, 'Fixture')
  assert.equal(dto.providerId, 'openai')
  assert.equal(dto.baseUrl, 'https://api.openai.com')
  assert.equal(dto.hasCredential, true)
  assert.equal(dto.configuredFields.pluginId, 'openai-image')
  assert.ok(dto.keyFingerprint)
  assert.notEqual(state.row?.payload_encrypted, secret)
  assert.ok(!JSON.stringify({ dto, calls }).includes(secret))
  assert.ok(calls.some(call => call.args[1] === 'provider_credential.create'))
})

test('metadata edit preserves secret and test results, while rotating resets testing without discarding a request', async t => {
  const { calls, state } = fixture(t)
  await result(await createProviderCredential(actor, input), 200)
  const saved = state.row?.payload_encrypted
  const renamed = await result(await updateProviderCredential(actor, id, { displayName: 'Renamed', enabled: false }), 200)
  assert.deepEqual([renamed.displayName, renamed.enabled, renamed.lastTestStatus], ['Renamed', false, 'success'])
  assert.equal(state.row?.payload_encrypted, saved)

  await result(await updateProviderCredential(actor, id, { providerId: 'anthropic' }), 422, 'SECRET_REQUIRED_FOR_REDIRECT')
  await result(await updateProviderCredential(actor, id, { providerId: 'anthropic', secret: rotated }), 400, 'INVALID_INPUT')
  delete process.env.APP_MASTER_KEY
  await result(await updateProviderCredential(actor, id, { secret: rotated }), 500, 'CREDENTIAL_ENCRYPT_FAILED')
  process.env.APP_MASTER_KEY = '0123456789abcdef'.repeat(4)
  assert.ok(state.row)
  state.row.test_requested_at = now
  const rotation = await result(await updateProviderCredential(actor, id, { secret: rotated, schemaVersion: 2 }), 200)
  assert.equal(rotation.schemaVersion, 2)
  assert.equal(rotation.lastTestStatus, 'pending')
  assert.equal(rotation.lastTestedAt, undefined)
  assert.notEqual(state.row.payload_encrypted, saved)
  assert.ok(!JSON.stringify({ rotation, calls }).includes(rotated))
  const audits = calls.filter(call => call.args[1] === 'provider_credential.update')
  assert.deepEqual(audits.map(call => call.args[4]), [{ secretRotated: false, targetChanged: false }, { secretRotated: true, targetChanged: false }])
})

test('update distinguishes missing, invalid, and conflicting writes; removal respects model bindings', async t => {
  const { calls, state } = fixture(t)
  await result(await updateProviderCredential(actor, 'invalid', {}), 400, 'INVALID_INPUT')
  await result(await deleteProviderCredential(actor, 'invalid'), 400, 'INVALID_INPUT')
  await result(await updateProviderCredential(actor, id, {}), 404, 'NOT_FOUND')
  await result(await deleteProviderCredential(actor, id), 404, 'NOT_FOUND')
  await result(await createProviderCredential(actor, input), 200)
  await result(await updateProviderCredential(actor, id, { schemaVersion: 0 }), 400, 'INVALID_INPUT')
  state.race = 'conflict'
  await result(await updateProviderCredential(actor, id, { enabled: false }), 409, 'CONFLICT')
  state.race = 'missing'
  await result(await updateProviderCredential(actor, id, { enabled: false }), 404, 'NOT_FOUND')
  assert.ok(!calls.some(call => call.args[1] === 'provider_credential.update'))
  state.used = true
  await result(await deleteProviderCredential(actor, id), 409, 'CREDENTIAL_IN_USE')
  state.used = false
  assert.deepEqual(await result(await deleteProviderCredential(actor, id), 200), { deleted: true })
  assert.equal(state.row, undefined)
  assert.ok(calls.some(call => call.args[1] === 'provider_credential.delete'))
})
