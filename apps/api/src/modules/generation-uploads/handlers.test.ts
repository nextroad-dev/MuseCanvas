import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdtemp, rm, stat } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test, { type TestContext } from 'node:test'
import { db, type ResolvedLocalStorageConfig } from '@musecanvas/database'
import type { Actor } from '../../auth/security'
import { LocalStorageDriver } from '../../shared/storage/local-driver'
import { receiveMediaUpload } from '../media/handlers'
import { invalidateRuntimeSettings } from '../settings/runtime'
import { MAX_ACTIVE_UPLOADS } from './constants'
import { completeGenerationUpload, createGenerationUpload, deleteGenerationUpload } from './handlers'

const uploadId = '00000000-0000-4000-8000-000000000001'
const owner = '00000000-0000-4000-8000-000000000002'
const mime = 'image/png'
const key = `inputs/${owner}/${uploadId}.png`
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAIAAAACACAIAAABMXPacAAABWklEQVR4nO3OQQ0AMBAEofVv+iqDxzRBALvtg/wgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwgzg/i/CDOD+L8IM4P4vwg7gEgaMOyrMtNTwAAAABJRU5ErkJggg==', 'base64')
const actor: Actor = { id: owner, email: 'owner@example.invalid', role: 'user', status: 'active', createdAt: '2026-01-01T00:00:00Z' }

interface UploadRow {
  id: string
  object_key: string
  created_by: string
  status: string
  expires_at: Date
  mime_type: string
  size_bytes: number
  deleted_at: Date | null
  width?: number
  height?: number
  checksum?: string
}
interface Statement { sql: string; args: unknown[] }

async function errorCode(response: Response, status: number, code: string) {
  assert.equal(response.status, status)
  assert.equal((await response.json()).error.code, code)
}

async function fixture(t: TestContext) {
  const root = await mkdtemp(join(tmpdir(), 'muse-upload-handler-'))
  const saved = { APP_MASTER_KEY: process.env.APP_MASTER_KEY, REDIS_URL: process.env.REDIS_URL }
  process.env.APP_MASTER_KEY = '0123456789abcdef'.repeat(4)
  process.env.REDIS_URL = 'redis://127.0.0.1:1'
  t.mock.method(console, 'error', () => {})
  invalidateRuntimeSettings()
  t.after(async () => {
    invalidateRuntimeSettings()
    for (const [k, v] of Object.entries(saved)) {
      if (v === undefined) delete process.env[k]
      else process.env[k] = v
    }
    await rm(root, { recursive: true, force: true })
  })

  const config: ResolvedLocalStorageConfig = {
    driver: 'local', source: 'database', configured: true, root, signedUrlTtlSeconds: 900, revision: 1,
  }
  const storage = new LocalStorageDriver(config)
  const rowFixture = (extra: Partial<UploadRow> = {}): UploadRow => ({
    id: uploadId, object_key: key, created_by: owner, status: 'pending',
    expires_at: new Date(Date.now() + 60_000), mime_type: mime, size_bytes: png.length, deleted_at: null, ...extra,
  })
  const calls: Statement[] = []
  const state = {
    row: null as UploadRow | null,
    active: 0,
    mirrorDown: false,
    finalRace: null as 'ready' | 'deleted' | null,
  }
  async function query(sql: string, args: unknown[] = []) {
    const s = sql.replace(/\s+/g, ' ').trim()
    calls.push({ sql: s, args })
    if (s.includes('FROM object_storage_settings')) return { rows: [{
      storage_driver: 'local', local_root: root, status: 'configured', revision: 1, updated_at: new Date(),
      signed_url_ttl_seconds: 900, secret_encrypted: null,
    }] }
    if (s.includes('SELECT config_revision')) return { rows: [{ config_revision: 1 }] }
    if (s.includes('FROM runtime_settings') || s.includes('FROM site_settings') || s.includes('FROM smtp_settings')) return { rows: [] }
    if (s.includes('media_uploads')) {
      if (state.mirrorDown) throw new Error('legacy schema')
      return { rows: [] }
    }
    if (s === 'BEGIN' || s === 'COMMIT' || s === 'ROLLBACK' || s.startsWith('SELECT id FROM users')) return { rows: [] }
    if (s.includes('SELECT count(')) return { rows: [{ count: state.active }] }
    if (s.startsWith('INSERT INTO generation_input_images')) {
      state.row = rowFixture({ id: String(args[0]), created_by: String(args[1]), object_key: String(args[2]), mime_type: String(args[3]), size_bytes: Number(args[4]) })
      return { rows: [{ id: state.row.id, expires_at: state.row.expires_at }] }
    }
    if (s.startsWith('DELETE FROM generation_input_images')) {
      assert.equal(args[0], state.row?.id)
      state.row = null
      return { rows: [] }
    }
    if (s.startsWith('SELECT') && s.includes('FROM generation_input_images')) {
      const row = state.row
      return { rows: row && row.id === args[0] && row.created_by === args[1] && (!s.includes('deleted_at IS NULL') || !row.deleted_at) ? [row] : [] }
    }
    if (s.startsWith('UPDATE generation_input_images')) {
      const row = state.row
      assert.ok(row)
      if (s.includes("SET status='ready'")) {
        assert.deepEqual(args.slice(3), [row.id, row.created_by])
        const isDeleted = state.finalRace === 'deleted'
        Object.assign(row, { width: args[0], height: args[1], checksum: args[2], status: isDeleted ? 'deleted' : 'ready', deleted_at: isDeleted ? new Date() : null })
        return { rows: state.finalRace ? [] : [row] }
      }
      if (s.includes('created_by=$2') && (row.created_by !== args[1] || row.id !== args[0] || row.status === 'attached' || row.deleted_at)) return { rows: [] }
      assert.equal(args[0], row.id)
      Object.assign(row, { status: 'deleted', deleted_at: new Date() })
      return { rows: [row] }
    }
    return assert.fail(`Unexpected SQL: ${s}`)
  }
  t.mock.method(db(), 'query', query)
  t.mock.method(db(), 'connect', async () => ({ query, release() {} }))
  return { root, state, calls, config, storage, rowFixture }
}

test('upload follows signed local upload, verifies bytes and checksum, then deletes both records and object', async t => {
  const { root, state, calls, config } = await fixture(t)
  const created = await createGenerationUpload(actor, { mimeType: mime, sizeBytes: png.length })
  assert.equal(created.status, 201)
  const { data } = await created.json()
  assert.equal(data.id, state.row?.id)
  assert.ok(Date.parse(data.expiresAt) > Date.now())
  assert.equal(state.row?.status, 'pending')
  assert.ok(calls.findIndex(call => call.sql.includes('FOR UPDATE')) < calls.findIndex(call => call.sql.includes('SELECT count')))
  assert.ok(calls.some(call => call.sql.startsWith('INSERT INTO media_uploads') && call.args[0] === data.id))

  const form = new FormData()
  form.append('file', new Blob([new Uint8Array(png)], { type: mime }), 'test.png')
  const uploaded = await receiveMediaUpload(new Request(new URL(data.uploadUrl, 'https://muse.test'), { method: 'POST', body: form }), { resolveConfig: async () => config })
  assert.equal(uploaded.status, 204)
  const completed = await completeGenerationUpload(actor, data.id)
  assert.equal(completed.status, 200)
  const image = (await completed.json()).data
  assert.equal(image.checksum, createHash('sha256').update(png).digest('hex'))
  assert.deepEqual([image.mimeType, image.width, image.height, image.sizeBytes], [mime, 128, 128, png.length])
  assert.ok(image.imageUrl)
  assert.ok(calls.some(call => call.sql.includes("UPDATE media_uploads SET status='ready'") && call.args[3] === data.id))
  const replay = await completeGenerationUpload(actor, data.id)
  assert.equal(replay.status, 200)
  assert.equal((await replay.json()).data.id, data.id)

  const objectPath = join(root, state.row!.object_key)
  assert.equal((await stat(objectPath)).size, png.length)
  for (let attempt = 0; attempt < 2; attempt++) {
    const removed = await deleteGenerationUpload(actor, data.id)
    assert.equal(removed.status, 200)
    assert.deepEqual((await removed.json()).data, { deleted: true })
  }
  assert.equal(state.row?.status, 'deleted')
  await assert.rejects(stat(objectPath), { code: 'ENOENT' })
})

test('create validates metadata, caps pending quota, and compensates on signing failure', async t => {
  const { state, calls } = await fixture(t)
  await errorCode(await createGenerationUpload(actor, null), 400, 'INVALID_INPUT')
  await errorCode(await createGenerationUpload(actor, { mimeType: 'image/gif', sizeBytes: 1 }), 400, 'INVALID_INPUT')
  for (const sizeBytes of [0, -1, 1.5, Infinity, 2 ** 50]) {
    await errorCode(await createGenerationUpload(actor, { mimeType: mime, sizeBytes }), 400, 'INVALID_INPUT_IMAGE_SIZE')
  }
  state.active = MAX_ACTIVE_UPLOADS
  await errorCode(await createGenerationUpload(actor, { mimeType: mime, sizeBytes: png.length }), 429, 'UPLOAD_QUOTA_EXCEEDED')
  assert.ok(!calls.some(call => call.sql.startsWith('INSERT INTO generation_input_images')))
  state.active = 0
  delete process.env.APP_MASTER_KEY
  await errorCode(await createGenerationUpload(actor, { mimeType: 'image/jpeg', sizeBytes: png.length }), 503, 'UPLOAD_SIGN_FAILED')
  assert.equal(state.row, null)
  assert.match(String(calls.find(call => call.sql.startsWith('INSERT INTO generation_input_images'))?.args[2]), /\.jpg$/)
})

test('complete and delete check ownership, state and replay handling', async t => {
  const { state, rowFixture, calls } = await fixture(t)
  await errorCode(await completeGenerationUpload(actor, 'bad'), 400, 'INVALID_INPUT')
  await errorCode(await deleteGenerationUpload(actor, 'bad'), 400, 'INVALID_INPUT')
  await errorCode(await completeGenerationUpload(actor, uploadId), 404, 'NOT_FOUND')
  state.row = rowFixture({ created_by: 'not-owner' })
  await errorCode(await completeGenerationUpload(actor, uploadId), 404, 'NOT_FOUND')
  assert.equal((await deleteGenerationUpload(actor, uploadId)).status, 200)
  assert.equal(state.row.status, 'pending')
  state.row = rowFixture({ status: 'attached' })
  assert.equal((await completeGenerationUpload(actor, uploadId)).status, 200)
  await errorCode(await deleteGenerationUpload(actor, uploadId), 409, 'IMAGE_ATTACHED')
  state.row = rowFixture({ status: 'unknown' })
  await errorCode(await completeGenerationUpload(actor, uploadId), 409, 'INVALID_STATE')
  assert.ok(!calls.some(call => call.sql.includes("UPDATE media_uploads SET status='deleted'")))
})

test('complete removes expired, misdeclared, or malformed files but leaves a not-yet-uploaded row pending', async t => {
  const { root, state, rowFixture, storage } = await fixture(t)
  state.row = rowFixture()
  await errorCode(await completeGenerationUpload(actor, uploadId), 400, 'INPUT_IMAGE_UNAVAILABLE')
  assert.equal(state.row.status, 'pending')
  const invalid = Buffer.from('not a PNG')
  for (const [extra, bytes, status, code] of [
    [{ expires_at: new Date(1) }, png, 410, 'UPLOAD_EXPIRED'],
    [{ size_bytes: png.length - 1 }, png, 400, 'INVALID_INPUT_IMAGE_SIZE'],
    [{ size_bytes: invalid.length }, invalid, 400, 'INVALID_INPUT_IMAGE'],
    [{ mime_type: 'image/jpeg' }, png, 400, 'INVALID_INPUT_IMAGE'],
  ] as const) {
    state.row = rowFixture(extra)
    await storage.putBytes(key, bytes, mime)
    await errorCode(await completeGenerationUpload(actor, uploadId), status, code)
    assert.equal(state.row.status, 'deleted')
    await assert.rejects(stat(join(root, key)), { code: 'ENOENT' })
  }
})

test('concurrent completion rechecks the winning row and handles an unavailable media mirror', async t => {
  const { state, rowFixture, storage } = await fixture(t)
  state.mirrorDown = true
  await storage.putBytes(key, png, mime)
  state.row = rowFixture()
  state.finalRace = 'ready'
  const success = await completeGenerationUpload(actor, uploadId)
  assert.equal(success.status, 200)
  assert.equal((await success.json()).data.checksum, createHash('sha256').update(png).digest('hex'))
  state.row = rowFixture()
  state.finalRace = 'deleted'
  await errorCode(await completeGenerationUpload(actor, uploadId), 409, 'INVALID_STATE')
})

test('endpoint rate windows reject excess calls before processing upload identifiers', async t => {
  await fixture(t)
  const isolated = { ...actor, id: 'rate-limit-fixture' }
  for (const fn of [
    () => createGenerationUpload(isolated, null),
    () => completeGenerationUpload(isolated, 'bad'),
    () => deleteGenerationUpload(isolated, 'bad'),
  ]) {
    for (let count = 0; count < 60; count++) assert.equal((await fn()).status, 400)
    await errorCode(await fn(), 429, 'RATE_LIMITED')
  }
})
