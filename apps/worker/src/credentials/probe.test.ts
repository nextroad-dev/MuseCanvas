import assert from 'node:assert/strict'
import test, { type TestContext } from 'node:test'
import { db } from '@musecanvas/database'
import { encryptApiKey, NormalizedProviderError, type ProviderConfig } from '@musecanvas/providers'
import { resolveMediaPlugin } from '../plugins/availability'
import { CREDENTIAL_PROBE_TIMEOUT_MS, credentialProbeErrorCode, probeCandidates, probeCredential, resolveCredentialPlugin, runCredentialTests } from './probe'

test('connectivity probes use one complete plugin identity and never mix sources', () => {
  assert.deepEqual(
    resolveCredentialPlugin({ plugin_id: 'seedream-image', plugin_version: '1.1.0' }, {}),
    { pluginId: 'seedream-image', pluginVersion: '1.1.0' },
  )
  assert.deepEqual(
    resolveCredentialPlugin(null, { configured_fields: { pluginId: 'openai-image', pluginVersion: '1.1.0' } }),
    { pluginId: 'openai-image', pluginVersion: '1.1.0' },
  )
  assert.deepEqual(
    resolveCredentialPlugin(null, { configured_fields: JSON.stringify({ pluginId: 'openai-image', pluginVersion: '1.0.0' }) }),
    { pluginId: 'openai-image', pluginVersion: '1.0.0' },
  )
  // The linked model wins over the credential's template hint.
  assert.deepEqual(
    resolveCredentialPlugin(
      { plugin_id: 'seedream-image', plugin_version: '1.1.0' },
      { configured_fields: { pluginId: 'openai-image', pluginVersion: '1.1.0' } },
    ),
    { pluginId: 'seedream-image', pluginVersion: '1.1.0' },
  )
  assert.equal(resolveCredentialPlugin(null, {}), null)
  assert.equal(resolveCredentialPlugin({ plugin_id: 'seedream-image' }, {}), null)
  assert.equal(resolveCredentialPlugin({ plugin_id: 'seedream-image' }, { configured_fields: { pluginVersion: '1.1.0' } }), null)
  assert.equal(resolveCredentialPlugin({ plugin_version: '1.1.0' }, { configured_fields: { pluginId: 'openai-image' } }), null)
  assert.deepEqual(
    resolveCredentialPlugin({ plugin_id: 'seedream-image' }, { configured_fields: { pluginId: 'openai-image', pluginVersion: '1.1.0' } }),
    { pluginId: 'openai-image', pluginVersion: '1.1.0' },
  )
})

test('without a named plugin, any available plugin the credential could back may probe it', () => {
  const keys = (row: { provider_id: string; schema_id: string; base_url: string | null }) =>
    probeCandidates(row).map(key => `${key.pluginId}@${key.pluginVersion}`).sort()
  // One Ark account: both Seedream versions and Seedance.
  assert.deepEqual(
    keys({ provider_id: 'volcengine', schema_id: 'legacy-api-key-v1', base_url: null }),
    ['seedance-video@1.0.0', 'seedream-image@1.0.0', 'seedream-image@1.1.0'],
  )
  // A gateway endpoint rules out the pinned 1.1.0 image plugin.
  assert.deepEqual(
    keys({ provider_id: 'openai', schema_id: 'legacy-api-key-v1', base_url: 'https://gateway.example.com' }),
    ['openai-image@1.0.0'],
  )
  // Language-only accounts have no media plugin to probe with.
  assert.deepEqual(keys({ provider_id: 'anthropic', schema_id: 'legacy-api-key-v1', base_url: null }), [])
})

test('probe failures map onto the stable credential-test vocabulary', () => {
  const normalized = (code: string, status?: number) =>
    NormalizedProviderError.create('p', '1.0.0', code as never, 'detail', status === undefined ? undefined : { status })
  assert.equal(credentialProbeErrorCode(normalized('PROVIDER_REJECTED')), 'PROVIDER_REJECTED')
  assert.equal(credentialProbeErrorCode(normalized('PROVIDER_NOT_CONFIGURED')), 'PLUGIN_NOT_REGISTERED')
  assert.equal(credentialProbeErrorCode(new Error('HTTP_503')), 'PROVIDER_TEMPORARY_ERROR')
  assert.equal(credentialProbeErrorCode(new Error('HTTP_401')), 'PROVIDER_REJECTED')
  assert.equal(credentialProbeErrorCode(new Error('something odd')), 'CONNECTIVITY_FAILED')
})

test('credential Worker forwards the opaque claim fence, and does not settle a deleted claim', async () => {
  const settled: unknown[] = []
  const requestedAt = new Date('2026-12-07T10:01:00Z')
  const count = await runCredentialTests({
    async claim() {
      return [
        { id: 'first', requestedBy: 'actor', requestedAt, claimToken: 'opaque-current-claim' },
        { id: 'gone', requestedBy: null, requestedAt, claimToken: 'opaque-gone-claim' },
      ]
    },
    async probe(id) { return id === 'first' ? { status: 'success' } : null },
    async record(...arguments_) { settled.push(arguments_); return true },
  })
  assert.equal(count, 2)
  assert.deepEqual(settled, [['first', { status: 'success' }, { actorId: 'actor', requestedAt, claimToken: 'opaque-current-claim' }]])
})

function probeFixture(t: TestContext) {
  const original = process.env.APP_MASTER_KEY
  process.env.APP_MASTER_KEY = 'c1'.repeat(32)
  t.after(() => {
    if (original === undefined) delete process.env.APP_MASTER_KEY
    else process.env.APP_MASTER_KEY = original
  })
  const fixture = {
    credential: { id: 'credential', provider_id: 'volcengine', schema_id: 'legacy-api-key-v1',
      enabled: true, api_key_encrypted: encryptApiKey('fixture-key'), base_url: null } as Record<string, unknown> | null,
    linked: null as Record<string, unknown> | null,
    model: null as Record<string, unknown> | null,
  }
  t.mock.method(db(), 'query', async (sql: string, values: unknown[]) => {
    if (sql.includes('FROM provider_credentials')) {
      assert.deepEqual(values, ['credential'])
      return { rows: fixture.credential ? [fixture.credential] : [] }
    }
    if (sql.includes('WHERE provider_credential_id=$1')) return { rows: fixture.linked ? [fixture.linked] : [] }
    if (sql.includes("model_kind='language'")) {
      assert.deepEqual(values, ['model'])
      return { rows: fixture.model ? [fixture.model] : [] }
    }
    assert.fail('Unexpected probe SQL: ' + sql)
  })
  return fixture
}

test('media connectivity tests dispatch through a declared plugin and preserve negative results', async t => {
  const fixture = probeFixture(t)
  const plugin = resolveMediaPlugin('seedance-video', '1.0.0')
  assert.ok(plugin.probe)
  let healthy = true
  const probe = t.mock.method(plugin as typeof plugin & { probe: NonNullable<typeof plugin.probe> }, 'probe', async (config: ProviderConfig) => {
    assert.equal(config.timeoutMs, CREDENTIAL_PROBE_TIMEOUT_MS)
    assert.deepEqual(config.credential && 'apiKey' in config.credential ? config.credential.apiKey : null, 'fixture-key')
    return { healthy, latencyMs: 0 }
  })
  fixture.linked = { id: 'model', model_kind: 'video', plugin_id: 'seedance-video', plugin_version: '1.0.0' }
  assert.deepEqual(await probeCredential('credential'), { status: 'success' })
  healthy = false
  assert.deepEqual(await probeCredential('credential'), { status: 'failed', errorCode: 'PROVIDER_REJECTED' })
  fixture.linked.plugin_version = '99.0.0'
  assert.deepEqual(await probeCredential('credential'), { status: 'failed', errorCode: 'PLUGIN_NOT_REGISTERED' })
  assert.equal(probe.mock.callCount(), 2)
})

test('language connectivity uses the linked model and makes a bounded structured completion', async t => {
  const fixture = probeFixture(t)
  fixture.linked = { id: 'model', model_kind: 'language' }
  assert.deepEqual(await probeCredential('credential'), { status: 'failed', errorCode: 'PROMPT_MODEL_NOT_CONFIGURED' })
  fixture.model = { vendor_model_id: 'test-model', language_protocol: 'openai_chat', max_output_tokens: 50,
    base_url: 'https://api.openai.com/v1' }
  const fetch = t.mock.method(globalThis, 'fetch', async (url: string, init?: RequestInit) => {
    assert.equal(new URL(url).pathname, '/v1/chat/completions')
    const body = JSON.parse(String(init?.body))
    assert.equal(body.model, 'test-model')
    assert.equal(body.max_completion_tokens, 50)
    assert.equal(body.response_format?.json_schema?.name, 'connectivity_test')
    return Response.json({ choices: [{ message: { content: '{"ok":"yes"}' } }] })
  })
  assert.deepEqual(await probeCredential('credential'), { status: 'success' })
  assert.equal(fetch.mock.callCount(), 1)
})

test('missing, empty, and invalid credential rows never reach a provider', async t => {
  const fixture = probeFixture(t)
  const fetch = t.mock.method(globalThis, 'fetch', () => assert.fail('unexpected probe call'))
  assert.ok(fixture.credential)
  fixture.credential.api_key_encrypted = null
  assert.deepEqual(await probeCredential('credential'), { status: 'failed', errorCode: 'NO_API_KEY' })
  fixture.credential.api_key_encrypted = 'invalid-envelope'
  assert.deepEqual(await probeCredential('credential'), { status: 'failed', errorCode: 'INVALID_CREDENTIAL' })
  fixture.credential = null
  assert.equal(await probeCredential('credential'), null)
  assert.equal(fetch.mock.callCount(), 0)
})
