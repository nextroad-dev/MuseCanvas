import assert from 'node:assert/strict'
import test from 'node:test'
import { createHash } from 'node:crypto'
import { createEditMask } from '@musecanvas/providers'
import { MAX_MASK_BYTES, type ModelCapabilities } from '@musecanvas/contracts'
import { prepareImageEditCommand, createStableUploadIds } from './prepare'
import { storeReadyInputImage, claimKeyedInputRow, promoteKeyedInputRow, type ReadyInputWrite } from './input-rows'
import type { ImageEditStoragePorts, SqlClient } from '../ports'
import { MediaServiceError } from '../errors'

const ownerId = '11111111-1111-4111-8111-111111111111'
const assetId = '22222222-2222-4222-8222-222222222222'
const modelId = '33333333-3333-4333-8333-333333333333'
const capabilities: ModelCapabilities = {
  modes: ['text_to_image', 'image_to_image', 'inpaint'], declaredBy: 'plugin-manifest', maxCount: 1, supportedMediaKinds: ['image'],
  parameters: [{ name: 'size', type: 'enum', options: ['1024x1024'], defaultValue: '1024x1024' }],
  inputSlots: [
    { role: 'reference_image', allowedMediaKinds: ['image'], required: false, minCount: 0, maxCount: 1 },
    { role: 'mask', allowedMediaKinds: ['image'], required: false, minCount: 0, maxCount: 1 },
  ],
}
const bytes = await createEditMask({ imageWidth: 1024, imageHeight: 1024, selection: { x: 0, y: 0, width: 32, height: 32 } })

function fixture(owned = true, expiredPreparation = false, ownerActive = true) {
  const queries: Array<{ sql: string; params: unknown[] }> = []
  const puts: string[] = []
  const deletes: string[] = []
  let inTransaction = false
  let preparation: Record<string, unknown> | undefined
  let keyedRow: Record<string, unknown> | undefined
  let queryOverride: ((sql: string, params: unknown[]) => Awaited<ReturnType<SqlClient['query']>> | undefined) | undefined
  const client: SqlClient = { query: async (sql, params = []) => {
    queries.push({ sql, params })
    const override = queryOverride?.(sql, params)
    if (override) return override
    if (sql.startsWith('SELECT id FROM users')) return { rows: ownerActive ? [{ id: ownerId }] : [] }
    if (sql.includes('FROM model_configs')) return { rows: [{ id: modelId, model_kind: 'image', capabilities }] }
    if (sql.includes('FROM assets')) return { rows: owned ? [{ id: assetId, object_key: 'source.png', mime_type: 'image/png' }] : [] }
    if (sql.startsWith('SELECT id FROM media_uploads WHERE')) return { rows: [{ id: params[0] }] }
    if (sql.startsWith('INSERT INTO media_uploads(') || sql.startsWith('INSERT INTO generation_input_images(')) { keyedRow = { created_by: params[1], object_key: params[2], mime_type: params[3], width: params[4], height: params[5], size_bytes: params[6], checksum: params[7], status: 'pending', expires_at: '2099-01-01T00:00:00Z', object_deleted_at: null }; return { rows: [] } }
    if (sql.startsWith('SELECT created_by, object_key, mime_type')) return { rows: keyedRow ? [keyedRow] : [] }
    if (sql.startsWith('UPDATE media_uploads SET expires_at') || sql.startsWith('UPDATE generation_input_images SET expires_at') || sql.startsWith("UPDATE media_uploads SET status='ready'") || sql.startsWith("UPDATE generation_input_images SET status='ready'")) return { rows: [] }
    if (sql.startsWith('SELECT owner_id,source_checksum,mask_checksum')) return { rows: preparation ? [{ ...preparation, preparation_live: !expiredPreparation }] : [] }
    if (sql.startsWith('INSERT INTO agent_media_mask_preparations')) { preparation ??= { owner_id: params[1], source_checksum: params[2], mask_checksum: params[3], width: params[4], height: params[5], preparation_version: 1 }; return { rows: [] } }
    assert.fail(`Unexpected SQL: ${sql}`)
  } }
  const ports: ImageEditStoragePorts = {
    db: () => client,
    runTransaction: async fn => { assert.equal(inTransaction, false); inTransaction = true; try { await fn(client) } finally { inTransaction = false } },
    readObjectBytes: async () => { assert.equal(inTransaction, false); return bytes },
    putObjectBytes: async key => { assert.equal(inTransaction, false); puts.push(key) },
    putReservedMask: async key => { assert.equal(inTransaction, false); puts.push(key) },
    deleteObject: async key => { assert.equal(inTransaction, false); deletes.push(key) },
    uploadLimits: async () => ({ maxImageBytes: 10_000_000, uploadTtlSeconds: 3600 }),
  }
  return { ports, queries, puts, deletes, setQueryOverride: (fn: typeof queryOverride) => { queryOverride = fn },
    deactivateOwner: () => { ownerActive = false }, reclaimInput: () => { assert.ok(keyedRow); keyedRow.status = 'deleted' } }
}
const input = () => ({ ownerId, modelId, prompt: 'Replace the selection', assetId, selection: { x: 32, y: 32, width: 64, height: 64 }, stableUploadIds: createStableUploadIds('owner:key') })

test('non-HTTP image edit preparation computes stable artifacts without staging on dry run', async () => {
  const f = fixture()
  const first = await prepareImageEditCommand({ ...input(), ports: f.ports, dryRun: true })
  const second = await prepareImageEditCommand({ ...input(), ports: f.ports, dryRun: true })
  assert.equal(first.success, true)
  assert.equal(second.success, true)
  if (!first.success || !second.success) return
  assert.deepEqual(first.data, second.data)
  assert.deepEqual(first.data.inputs[0], { assetId, role: 'reference_image', position: 0 })
  assert.equal(first.data.sourceChecksum, createHash('sha256').update(bytes).digest('hex'))
  assert.equal(first.data.parameters.count, 1)
  assert.equal(f.puts.length, 0)
  assert.ok(!f.queries.some(s => /INSERT|UPDATE/.test(s.sql)))
  assert.deepEqual(f.queries.find(s => s.sql.includes('FROM assets'))!.params, [assetId, ownerId])
})

test('reserved mask persistence fences immutable storage outside generation transactions', async () => {
  const f = fixture()
  const uploadId = '44444444-4444-4444-8444-444444444444'
  let persisted: ReadyInputWrite | undefined
  const result = await prepareImageEditCommand({ ...input(), ports: f.ports, agentPreparation: true, reservedMask: {
    uploadId, expiresAt: '2099-01-01T00:00:00Z', persist: async (row, put) => {
      persisted = row
      assert.equal(f.puts.length, 0)
      await put()
    },
  } })
  assert.equal(result.success, true)
  assert.equal(persisted?.uploadId, uploadId)
  assert.equal(persisted?.actorId, ownerId)
  assert.deepEqual(f.puts, [`inputs/${ownerId}/${uploadId}.png`])
  assert.ok(f.queries.some(call => call.sql.startsWith('INSERT INTO agent_media_mask_preparations')))
  assert.ok(f.queries.find(call => call.sql.startsWith('INSERT INTO agent_media_mask_preparations'))!.params.includes(createHash('sha256').update(bytes).digest('hex')))
  const denied = fixture()
  const rejected = await prepareImageEditCommand({ ...input(), ports: denied.ports, reservedMask: {
    uploadId, expiresAt: '2099-01-01T00:00:00Z', persist: async () => { throw new Error('PREPARATION_LEASE_LOST') },
  } })
  assert.equal(rejected.success, false)
  if (!rejected.success) assert.ok(rejected.error instanceof MediaServiceError)
  assert.equal(denied.puts.length, 0)
})

test('owner denial returns a typed error before reading or writing storage', async () => {
  const f = fixture(false)
  const result = await prepareImageEditCommand({ ...input(), ports: f.ports })
  assert.equal(result.success, false)
  if (!result.success) {
    assert.ok(result.error instanceof MediaServiceError)
    assert.equal(result.error.code, 'NOT_FOUND')
    assert.equal(result.error.status, 404)
  }
  assert.equal(f.puts.length, 0)
})

test('all staging row primitives propagate SQL errors immediately for caller rollback', async () => {
  const row: ReadyInputWrite = { uploadId: assetId, actorId: ownerId, objectKey: 'source.png', mimeType: 'image/png', width: 1024, height: 1024, sizeBytes: bytes.length, checksum: 'checksum', ttlSeconds: 3600 }
  for (const write of [storeReadyInputImage, claimKeyedInputRow, promoteKeyedInputRow]) {
    const statements: string[] = []
    const failure = Object.assign(new Error('synthetic missing schema'), { code: '42P01' })
    const client: SqlClient = { query: async sql => { statements.push(sql); throw failure } }
    await assert.rejects(write(client, row), error => error === failure)
    assert.equal(statements.length, 1)
    assert.match(statements[0], /FROM users.*FOR NO KEY UPDATE/)
  }
})


test('staging primitives lock and reject a deleted owner before any metadata writes', async () => {
  const row: ReadyInputWrite = { uploadId: assetId, actorId: ownerId, objectKey: 'source.png', mimeType: 'image/png', width: 1024, height: 1024, sizeBytes: bytes.length, checksum: 'checksum', ttlSeconds: 3600 }
  for (const write of [storeReadyInputImage, claimKeyedInputRow, promoteKeyedInputRow]) {
    const statements: string[] = []
    const client: SqlClient = { query: async (sql, params) => { statements.push(sql); assert.deepEqual(params, [ownerId]); return { rows: [] } } }
    await assert.rejects(write(client, row), /INPUT_OWNER_INACTIVE/)
    assert.equal(statements.length, 1)
    assert.match(statements[0], /status='active' AND deleted_at IS NULL FOR NO KEY UPDATE/)
  }
})

test('deletion between keyed object PUT and promotion prevents provenance while leaving the pending TTL row', async () => {
  const f = fixture()
  const put = f.ports.putObjectBytes
  f.ports.putObjectBytes = async (...args) => { await put(...args); f.deactivateOwner() }
  const result = await prepareImageEditCommand({ ...input(), ports: f.ports, agentPreparation: true })
  assert.equal(result.success, false)
  if (!result.success) assert.equal(result.error.status, 403)
  assert.equal(f.puts.length, 1)
  assert.ok(f.queries.some(call => call.sql.startsWith('INSERT INTO media_uploads')))
  assert.ok(!f.queries.some(call => call.sql.startsWith('INSERT INTO agent_media_mask_preparations')))
})

test('keyed preparation refuses an expired immutable provenance while its upload is still live', async () => {
  const f = fixture(true, true)
  const result = await prepareImageEditCommand({ ...input(), ports: f.ports, agentPreparation: true })
  assert.equal(result.success, false)
  if (!result.success) {
    assert.equal(result.error.code, 'IDEMPOTENCY_CONFLICT')
    assert.equal(result.error.status, 409)
    assert.match(result.error.message, /新的请求标识/)
  }
  const identity = f.queries.find(call => call.sql.startsWith('SELECT owner_id,source_checksum,mask_checksum'))!
  assert.match(identity.sql, /clock_timestamp\(\)<expires_at AS preparation_live/)
  const ready = f.queries.find(call => call.sql.startsWith('SELECT id FROM media_uploads WHERE'))!
  assert.match(ready.sql, /status='ready'[\s\S]*clock_timestamp\(\)<expires_at/)
  assert.equal(String(ready.params[2]).length, 64)
  assert.ok(!f.queries.some(call => call.sql.startsWith('UPDATE agent_media_mask_preparations')))
})

test('Agent preparation refuses ordinary RGB PNG before provenance, and manual preparation leaves Core provenance off', async () => {
  const opaquePng = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAoUlEQVR4nO2SQQkAQRDDqqRKTkn8C1kR9wgDhQpIQtOP04tO0AmgV+wuxN1FJ+gE0Ct2F+LuohN0AugVuwtxd9EJOgH0it2FuLvoBJ0AesXuQtxddIJOAL1idyHuLjpBJ4BesbsQdxedoBNAr9hdiLuLTtAJoFfsLsTdRSfoBNArdhfi7qITdALoFbsLcXfRCToB9Irdhbi76ASdAHrFPxd6WAxApm1NYrAAAAAASUVORK5CYII=', 'base64')
  const f = fixture()
  const invalidMask = await prepareImageEditCommand({ ownerId, modelId, assetId, prompt: 'edit', maskBytes: opaquePng, ports: f.ports, agentPreparation: true })
  assert.equal(invalidMask.success, false)
  assert.equal(f.puts.length, 0)
  assert.ok(!f.queries.some(call => call.sql.includes('agent_media_mask_preparations')))
  const manual = fixture()
  const uploadId = '44444444-4444-4444-8444-444444444444'
  const prepared = await prepareImageEditCommand({ ...input(), ports: manual.ports, reservedMask: {
    uploadId, expiresAt: '2099-01-01T00:00:00Z', persist: async (_row, put) => put(),
  } })
  assert.equal(prepared.success, true)
  assert.ok(!manual.queries.some(call => call.sql.includes('agent_media_mask_preparations')))
})

test('image edit validates exclusive inputs before touching dependencies', async () => {
  const variants = [
    { imageBytes: bytes },
    { assetId: undefined },
    { maskBytes: bytes },
    { selection: undefined },
    { assetId: 'not-an-id' },
  ]
  for (const variant of variants) {
    const f = fixture()
    const result = await prepareImageEditCommand({ ...input(), ...variant, ports: f.ports })
    assert.equal(result.success, false)
    if (!result.success) assert.equal(result.error.code, 'INVALID_INPUT')
    assert.deepEqual(f.queries, [])
    assert.deepEqual(f.puts, [])
  }
})

test('image edit refuses disabled and incompatible models without touching object storage', async () => {
  const variants = [
    { row: undefined, code: 'MODEL_NOT_AVAILABLE', status: 404 },
    { row: { model_kind: 'video' }, code: 'MODEL_NOT_AVAILABLE', status: 400 },
    { row: { model_kind: 'image', capabilities: { ...capabilities, inputSlots: [] } }, code: 'MODEL_MASK_NOT_SUPPORTED', status: 409 },
  ]
  for (const { row, code, status } of variants) {
    const f = fixture()
    f.setQueryOverride(sql => sql.includes('FROM model_configs') ? { rows: row ? [row] : [] } : undefined)
    f.ports.readObjectBytes = async () => assert.fail('invalid model must not read objects')
    const result = await prepareImageEditCommand({ ...input(), ports: f.ports })
    assert.equal(result.success, false)
    if (!result.success) {
      assert.equal(result.error.code, code)
      assert.equal(result.error.status, status)
    }
    assert.equal(f.queries.length, 1)
  }
})

test('image edit distinguishes unavailable, corrupt, oversized, and mistyped gallery images', async () => {
  const variants = [
    { mime: 'image/webp', payload: bytes, code: 'INVALID_INPUT_IMAGE' },
    { mime: 'image/jpeg', payload: bytes, code: 'INVALID_INPUT_IMAGE' },
    { mime: 'image/png', payload: Buffer.from('corrupt fixture'), code: 'INVALID_INPUT_IMAGE' },
    { mime: 'image/png', payload: undefined, code: 'INPUT_IMAGE_UNAVAILABLE' },
    { mime: 'image/png', payload: bytes, max: 2, code: 'INVALID_INPUT_IMAGE_SIZE' },
  ]
  for (const { mime, payload, max, code } of variants) {
    const f = fixture()
    f.setQueryOverride(sql => sql.includes('FROM assets') ? { rows: [{ id: assetId, object_key: 'src', mime_type: mime }] } : undefined)
    if (max) f.ports.uploadLimits = async () => ({ maxImageBytes: max, uploadTtlSeconds: 3600 })
    f.ports.readObjectBytes = async () => { if (!payload) throw new Error('object unavailable'); return payload }
    const result = await prepareImageEditCommand({ ...input(), ports: f.ports })
    assert.equal(result.success, false)
    if (!result.success) assert.equal(result.error.code, code)
    assert.deepEqual(f.puts, [])
  }
})

test('uploaded edit stages measured PNG bytes and an independent mask before returning job inputs', async () => {
  for (const keyed of [false, true]) {
    const f = fixture()
    f.ports.readObjectBytes = async () => assert.fail('uploaded images do not read the gallery')
    const result = await prepareImageEditCommand({
      ...input(), assetId: undefined, imageBytes: bytes, ports: f.ports,
      stableUploadIds: keyed ? input().stableUploadIds : undefined,
      quality: 'high', parameters: { count: 3, size: '768x768', style: 'natural' },
    })
    assert.equal(result.success, true)
    if (!result.success) continue
    const [source, mask] = result.data.inputs
    assert.ok(source.uploadId && mask.uploadId)
    assert.notEqual(source.uploadId, mask.uploadId)
    assert.deepEqual(f.puts, [source.uploadId, mask.uploadId].map(id => `inputs/${ownerId}/${id}.png`))
    assert.deepEqual(f.deletes, [])
    assert.deepEqual(result.data.parameters, { count: 1, size: '1024x1024', style: 'natural', quality: 'high' })
    assert.deepEqual(result.data.artifacts.source, { checksum: createHash('sha256').update(bytes).digest('hex'), width: 1024, height: 1024, sizeBytes: bytes.length })
    assert.equal(f.queries.filter(q => q.sql.startsWith('INSERT INTO media_uploads')).length, 2)
    if (keyed) assert.equal(source.uploadId, input().stableUploadIds.derive('source', result.data.sourceChecksum))
  }
})

test('empty, oversized and malformed uploaded sources never stage data', async () => {
  for (const [imageBytes, max, code] of [
    [Buffer.alloc(0), 10_000, 'INVALID_INPUT_IMAGE'],
    [bytes, 1, 'INVALID_INPUT_IMAGE_SIZE'],
    [Buffer.from('not an image'), 10_000, 'INVALID_INPUT_IMAGE'],
  ] as const) {
    const f = fixture()
    f.ports.uploadLimits = async () => ({ maxImageBytes: max, uploadTtlSeconds: 3600 })
    const result = await prepareImageEditCommand({ ...input(), assetId: undefined, imageBytes, ports: f.ports })
    assert.equal(result.success, false)
    if (!result.success) assert.equal(result.error.code, code)
    assert.deepEqual(f.puts, [])
  }
})

test('rectangle JSON is parsed and clamped; invalid rectangles never stage a mask', async () => {
  const regionText = JSON.stringify({ x: 1000, y: 1000, width: 200, height: 200 })
  const f = fixture()
  const selected = await prepareImageEditCommand({ ...input(), selection: undefined, regionText, ports: f.ports, dryRun: true })
  assert.equal(selected.success, true)
  if (selected.success) assert.deepEqual(selected.data.selection, { x: 1000, y: 1000, width: 24, height: 24 })
  for (const invalid of ['{', '[]', '{"x":4096,"y":0,"width":64,"height":64}']) {
    const result = await prepareImageEditCommand({ ...input(), selection: undefined, regionText: invalid, ports: f.ports })
    assert.equal(result.success, false)
    if (!result.success) assert.equal(result.error.code, 'INVALID_INPUT')
  }
  assert.deepEqual(f.puts, [])
})

test('a valid uploaded alpha mask is measured without generating a rectangle', async () => {
  const f = fixture()
  const result = await prepareImageEditCommand({ ...input(), selection: undefined, maskBytes: bytes, ports: f.ports, dryRun: true })
  assert.equal(result.success, true)
  if (result.success) {
    assert.equal(result.data.selection, undefined)
    assert.equal(result.data.artifacts.mask.width, 1024)
    assert.equal(result.data.artifacts.mask.height, 1024)
    assert.match(result.data.artifacts.mask.checksum, /^[0-9a-f]{64}$/)
  }
  assert.deepEqual(f.puts, [])
})

test('unkeyed storage failures compensate only the attempted upload or mask', async () => {
  for (const upload of [false, true]) {
    const f = fixture()
    const put = f.ports.putObjectBytes
    f.ports.putObjectBytes = async (...args) => { await put(...args); throw new Error('object store failed after PUT') }
    const result = await prepareImageEditCommand({
      ...input(), ports: f.ports, stableUploadIds: undefined,
      ...(upload ? { assetId: undefined, imageBytes: bytes } : {}),
    })
    assert.equal(result.success, false)
    if (!result.success) assert.equal(result.error.status, 503)
    assert.equal(f.puts.length, 1)
    assert.deepEqual(f.deletes, f.puts)
    assert.ok(f.queries.every(q => !q.sql.startsWith('INSERT INTO media_uploads')))
  }
})

test('late keyed PUT cleanup keeps attached bytes and fences successful orphan deletion', async () => {
  const fence = '2099-01-01 01:02:03.123456+00'
  for (const upload of [false, true]) for (const disposition of ['referenced', 'orphan', 'delete-fails', 'marker-fails'] as const) {
    const f = fixture()
    f.setQueryOverride((sql, params) => {
      if (sql.startsWith('SELECT id FROM generation_input_images WHERE id=$1 FOR UPDATE')) return { rows: [] }
      if (sql.startsWith('SELECT 1 FROM generation_job_inputs')) return { rows: disposition === 'referenced' ? [{ '1': 1 }] : [] }
      if (sql.includes("SET status='deleted'")) return { rows: sql.includes('RETURNING') ? [{ updated_at: fence }] : [] }
      if (sql.includes('SET object_deleted_at=now()')) {
        assert.equal(params[1], fence)
        if (disposition === 'marker-fails') throw new Error('db unavailable after object deletion')
        return { rows: [] }
      }
      return undefined
    })
    const put = f.ports.putObjectBytes
    const del = f.ports.deleteObject
    f.ports.putObjectBytes = async (...args) => { await put(...args); f.reclaimInput() }
    f.ports.deleteObject = async key => { await del(key); if (disposition === 'delete-fails') throw new Error('store unavailable') }
    const result = await prepareImageEditCommand({
      ...input(), ports: f.ports, ...(upload ? { assetId: undefined, imageBytes: bytes } : {}),
    })
    assert.equal(result.success, false)
    if (!result.success) assert.equal(result.error.code, 'IDEMPOTENCY_CONFLICT')
    assert.deepEqual(f.deletes, disposition === 'referenced' ? [] : f.puts)
    assert.equal(f.queries.filter(q => q.sql.includes('SET object_deleted_at=now()')).length,
      disposition === 'orphan' ? 2 : disposition === 'marker-fails' ? 1 : 0)
    const locks = f.queries.filter(q => /^SELECT id FROM .*FOR UPDATE/.test(q.sql))
    assert.match(locks[0].sql, /FROM media_uploads/)
    assert.match(locks[1].sql, /FROM generation_input_images/)
  }
})

test('mask bytes rejected by the decoder never create a pending upload', async () => {
  for (const [maskBytes, code] of [
    [Buffer.alloc(MAX_MASK_BYTES + 1), 'INVALID_INPUT_IMAGE_SIZE'],
    [Buffer.alloc(0), 'INVALID_INPUT_IMAGE'],
  ] as const) {
    const f = fixture()
    const result = await prepareImageEditCommand({ ...input(), selection: undefined, maskBytes, ports: f.ports })
    assert.equal(result.success, false)
    if (!result.success) assert.equal(result.error.code, code)
    assert.deepEqual(f.puts, [])
    assert.ok(!f.queries.some(q => q.sql.startsWith('INSERT INTO media_uploads')))
  }
})

test('a mask-capable model without a valid output size fails before staging a mask', async () => {
  const f = fixture()
  f.setQueryOverride(sql => sql.includes('FROM model_configs') ?
    { rows: [{ id: modelId, model_kind: 'image', capabilities: { ...capabilities, parameters: [] } }] } : undefined)
  const result = await prepareImageEditCommand({ ...input(), ports: f.ports })
  assert.equal(result.success, false)
  if (!result.success) assert.match(result.error.message, /未声明可用的输出尺寸/)
  assert.deepEqual(f.puts, [])
})

test('agent provenance does not acknowledge a mismatched stored preparation version', async () => {
  const f = fixture()
  const base = input()
  f.setQueryOverride(sql => {
    if (!sql.startsWith('SELECT owner_id,source_checksum,mask_checksum')) return undefined
    const claimed = f.queries.find(q => q.sql.startsWith('INSERT INTO agent_media_mask_preparations'))
    assert.ok(claimed)
    const [, owner_id, source_checksum, mask_checksum, width, height] = claimed.params
    return { rows: [{ owner_id, source_checksum, mask_checksum, width, height, preparation_live: true, preparation_version: 2 }] }
  })
  const result = await prepareImageEditCommand({ ...base, ports: f.ports, agentPreparation: true })
  assert.equal(result.success, false)
  if (!result.success) assert.equal(result.error.status, 503)
  assert.equal(f.puts.length, 1)
  assert.deepEqual(f.deletes, [], 'a keyed mask must not be deleted by a provenance writer')
})
