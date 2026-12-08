import assert from 'node:assert/strict'
import test from 'node:test'
import type pg from 'pg'
import { countActiveReservedRuns, getLatestProviderRunForJob, getProviderRunByClientToken,
  getProviderRunById, renewWorkerLease, updateProviderRunState, type ProviderRunRow } from './provider-runs'
import { getOutputIngestionByRunIndex, updateOutputIngestion, type OutputIngestionRow } from './output-ingestions'
import { createModelConfigRevision, getModelConfigRevisionByNumber } from './model-config-revisions'

type State = {
  sql: RegExp; values: unknown[]; rows?: object[]; error?: Error
}

function scripted(steps: State[]) {
  let i = 0
  const client = {
    query: async (sql: string, values: unknown[]) => {
      const step = steps[i++]
      assert.ok(step, sql)
      assert.match(sql.replace(/\s+/g, ' ').trim(), step.sql)
      assert.deepEqual(values, step.values)
      if (step.error) throw step.error
      return { rows: step.rows ?? [] }
    },
  } as unknown as pg.PoolClient
  return { client, done: () => assert.equal(i, steps.length) }
}
const now = new Date('2026-12-08T02:00:00Z')
const due = new Date('2026-12-08T02:01:00Z')
const run: ProviderRunRow = {
  id: 'run', job_id: 'job', attempt: 2, provider_id: 'provider', plugin_id: 'plugin',
  plugin_version: '1.1.0', operation_state: 'waiting', client_token: 'token', remote_id: 'remote',
  state_revision: 4, next_action_at: due, capacity_state: 'reserved', capacity_reservation_id: 'reservation',
  capacity_reserved_at: now, capacity_released_at: null, worker_lease_token: 'lease',
  worker_lease_expires_at: due, encrypted_state_payload: 'opaque', encrypted_state_key_id: 'key',
  output_manifest: null, error: null, submitted_at: now, provider_accepted_at: now, completed_at: null,
  created_at: now, updated_at: now,
}

test('worker reads stable run identities and only renews a still-live matching lease', async () => {
  const byId = /^SELECT \* FROM provider_runs WHERE id = \$1$/
  const byToken = /^SELECT \* FROM provider_runs WHERE client_token = \$1$/
  const latest = /^SELECT \* FROM provider_runs WHERE job_id = \$1 ORDER BY attempt DESC LIMIT 1$/
  const renewal = /^UPDATE provider_runs SET worker_lease_expires_at=now\(\)\+\(\$3\*interval '1 second'\),updated_at=now\(\) WHERE id=\$1 AND worker_lease_token=\$2 AND worker_lease_expires_at>now\(\) RETURNING id$/
  const f = scripted([
    { sql: byId, values: ['run'], rows: [run] },
    { sql: byId, values: ['unknown'] },
    { sql: byToken, values: ['token'], rows: [run] },
    { sql: byToken, values: ['unknown'] },
    { sql: latest, values: ['job'], rows: [run] },
    { sql: latest, values: ['unknown'] },
    { sql: renewal, values: ['run', 'lease', 50], rows: [{ id: 'run' }] },
    { sql: renewal, values: ['run', 'ended', 30] },
    { sql: /^SELECT count\(\*\).*capacity_state = 'reserved'.*AND plugin_id = \$2$/, values: ['provider', 'plugin'], rows: [{ count: '3' }] },
  ])
  const projected = await getProviderRunById(f.client, 'run')
  assert.equal(projected?.nextActionAt, due.toISOString())
  assert.equal(projected?.attempt, 2)
  assert.equal(await getProviderRunById(f.client, 'unknown'), null)
  assert.deepEqual(await getProviderRunByClientToken(f.client, 'token'), projected)
  assert.equal(await getProviderRunByClientToken(f.client, 'unknown'), null)
  assert.deepEqual(await getLatestProviderRunForJob(f.client, 'job'), projected)
  assert.equal(await getLatestProviderRunForJob(f.client, 'unknown'), null)
  assert.equal(await renewWorkerLease(f.client, { runId: 'run', leaseToken: 'lease', leaseDurationSeconds: 50 }), true)
  assert.equal(await renewWorkerLease(f.client, { runId: 'run', leaseToken: 'ended' }), false)
  assert.equal(await countActiveReservedRuns(f.client, 'provider', 'plugin'), 3)
  f.done()
})

test('run updates serialize provider outputs and release completed capacity without resetting reservation time', async () => {
  const outputManifest = { size: 1, outputs: ['asset'] }
  const error = { code: 'REMOTE_FAILURE', message: 'Fixture provider failure' }
  const f = scripted([
    {
      sql: /next_action_at = \$4, capacity_state = \$5, capacity_reserved_at = COALESCE\(capacity_reserved_at, now\(\)\), capacity_reservation_id = \$6, encrypted_state_payload = \$7, encrypted_state_key_id = \$8, output_manifest = \$9, error = \$10, provider_accepted_at = COALESCE\(provider_accepted_at, now\(\)\) WHERE id = \$1 AND state_revision = \$2 AND worker_lease_token = \$11 AND worker_lease_expires_at > now\(\)/,
      values: ['run', 4, 'importing', due, 'reserved', 'reservation', 'opaque', 'key', JSON.stringify(outputManifest), JSON.stringify(error), 'lease'],
      rows: [{ ...run, operation_state: 'importing', output_manifest: outputManifest, error, state_revision: 5 }],
    },
    {
      sql: /next_action_at = \$4, encrypted_state_payload = \$5, encrypted_state_key_id = \$6, output_manifest = \$7, error = \$8, completed_at = now\(\), capacity_state = 'released', capacity_released_at = COALESCE\(capacity_released_at, now\(\)\)/,
      values: ['run', 5, 'succeeded', null, null, null, null, null],
      rows: [{ ...run, operation_state: 'succeeded', output_manifest: null, error: null, completed_at: due, capacity_state: 'released' }],
    },
    {
      sql: /capacity_state = \$3, capacity_released_at = COALESCE\(capacity_released_at, now\(\)\) WHERE id = \$1 AND state_revision = \$2/,
      values: ['run', 3, 'released'],
    },
  ])
  const next = await updateProviderRunState(f.client, { runId: 'run', expectedStateRevision: 4,
    operationState: 'importing', nextActionAt: due.toISOString(), capacityState: 'reserved', capacityReservationId: 'reservation',
    encryptedStatePayload: 'opaque', encryptedStateKeyId: 'key', outputManifest, error, leaseToken: 'lease', providerAccepted: true })
  assert.equal(next?.stateRevision, 5)
  assert.deepEqual(next?.outputManifest, outputManifest)
  const completed = await updateProviderRunState(f.client, { runId: 'run', expectedStateRevision: 5,
    operationState: 'succeeded', nextActionAt: null, encryptedStatePayload: null, encryptedStateKeyId: null,
    outputManifest: null, error: null, completed: true })
  assert.equal(completed?.capacityState, 'released')
  assert.equal(completed?.completedAt, due.toISOString())
  assert.equal(await updateProviderRunState(f.client, { runId: 'run', expectedStateRevision: 3, capacityState: 'released' }), null)
  f.done()
})

test('ingestion retries retain timestamps, output index, checksum, and MIME metadata', async () => {
  const error = { code: 'TIMEOUT', message: 'No file yet' }
  const ingestion: OutputIngestionRow = {
    id: 'ingestion', job_id: 'job', run_id: 'run', output_index: 1, media_kind: 'image',
    storage_object_key: 'fixture/image.png', multipart_upload_id: 'part', checksum: 'sha256',
    size_bytes: '100', mime_type: 'image/png', ingestion_state: 'failed', asset_id: null,
    metadata: {}, error, download_started_at: now, download_completed_at: due,
    attached_at: null, created_at: now, updated_at: due,
  }
  const lookup = /^SELECT \* FROM output_ingestions WHERE run_id = \$1 AND output_index = \$2$/
  const f = scripted([
    {
      sql: /^UPDATE output_ingestions SET updated_at = now\(\), ingestion_state = \$2, multipart_upload_id = \$3, checksum = \$4, size_bytes = \$5, mime_type = \$6, error = \$7, download_started_at = COALESCE\(download_started_at, now\(\)\), download_completed_at = COALESCE\(download_completed_at, now\(\)\) WHERE id = \$1 RETURNING \*$/,
      values: ['ingestion', 'failed', 'part', 'sha256', 100, 'image/png', JSON.stringify(error)], rows: [ingestion],
    },
    { sql: lookup, values: ['run', 1], rows: [ingestion] },
    { sql: lookup, values: ['run', 2] },
  ])
  const changed = await updateOutputIngestion(f.client, { id: 'ingestion', ingestionState: 'failed', multipartUploadId: 'part',
    checksum: 'sha256', sizeBytes: 100, mimeType: 'image/png', error, downloadStarted: true, downloadCompleted: true })
  assert.equal(changed?.downloadCompletedAt, due.toISOString())
  assert.equal(changed?.sizeBytes, 100)
  assert.deepEqual(changed?.error, error)
  assert.deepEqual(await getOutputIngestionByRunIndex(f.client, 'run', 1), changed)
  assert.equal(await getOutputIngestionByRunIndex(f.client, 'run', 2), null)
  f.done()
})

test('revision lookup fences the model and preserves unrelated insert errors', async () => {
  const sql = /^SELECT \* FROM model_config_revisions WHERE model_id = \$1 AND revision = \$2$/
  const revision = {
    id: 'rev', model_id: 'model', revision: 4, provider_id: 'provider', plugin_id: 'plugin', plugin_version: '1.0.0',
    capabilities: {}, normalized_config: {}, defaults: {}, snapshot_digest: 'hash', created_at: now,
  }
  const backendError = new Error('database disconnected')
  const f = scripted([
    { sql, values: ['model', 4], rows: [revision] },
    { sql, values: ['other', 4] },
    { sql: /^SELECT id FROM model_configs WHERE id = \$1 FOR UPDATE$/, values: ['model'], rows: [{ id: 'model' }] },
    { sql: /^SELECT COALESCE\(MAX\(revision\)/, values: ['model'], rows: [{ next_rev: 5 }] },
    { sql: /^INSERT INTO model_config_revisions/, values: ['model', 5, 'provider', 'plugin', '1.0.0', null, null, null,
      null, '{}', '{}', '{}', 'new-hash', null], error: backendError },
  ])
  assert.equal((await getModelConfigRevisionByNumber(f.client, 'model', 4))?.snapshotDigest, 'hash')
  assert.equal(await getModelConfigRevisionByNumber(f.client, 'other', 4), null)
  await assert.rejects(createModelConfigRevision(f.client, { modelId: 'model', providerId: 'provider', pluginId: 'plugin',
    snapshotDigest: 'new-hash', capabilities: {} }), error => error === backendError)
  f.done()
})
