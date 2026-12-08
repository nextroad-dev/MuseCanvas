import assert from 'node:assert/strict'
import { test } from 'node:test'
import { clientApi } from '../services/client-api.ts'
import {
  UPLOAD_LIMITS, deleteReferenceUpload, galleryReferencePreview, isReferenceEligibleAsset,
  jobInputsToGenerationInputs, readImageDimensions, refreshGalleryAssetUrl, uploadReferenceFile,
  validateImageDimensions, validateReferenceSelection,
} from './reference-upload.ts'

test('reference images must be supported still-image formats, never a video', () => {
  assert.equal(isReferenceEligibleAsset({ mimeType: 'IMAGE/PNG', url: '/source.png' }), true)
  assert.equal(isReferenceEligibleAsset({ mimeType: 'image/jpeg', imageUrl: '/source' }), true)
  assert.equal(isReferenceEligibleAsset({ mimeType: 'image/webp', url: '/source.webp' }), false)
  assert.equal(isReferenceEligibleAsset({ mimeType: 'image/jpeg', url: '/source.MP4?sig=fixture' }), false)
  assert.equal(isReferenceEligibleAsset({ mediaKind: 'video', mimeType: 'image/jpeg' }), false)
  assert.equal(isReferenceEligibleAsset({ mimeType: 'video/quicktime' }), false)
  assert.equal(isReferenceEligibleAsset({}), false)
  assert.equal(galleryReferencePreview({ url: '/original', imageUrl: '/compat', thumbnailUrl: '/small' }), '/original')
  assert.equal(galleryReferencePreview({ imageUrl: '/compat' }), '/compat')
  assert.equal(galleryReferencePreview({}), '')
})

test('selection preserves valid order and applies format, size, total and slot caps', () => {
  const a = { name: 'a.png', size: 1024, type: 'image/png' }
  const gif = { name: 'skip.gif', size: 1024, type: 'image/gif' }
  const oversized = { name: 'oversized.jpg', size: UPLOAD_LIMITS.maxImageBytes + 1, type: 'image/jpeg' }
  const options = { selectedCount: 1, totalBytes: 0, maxInputs: 2 }
  const preflight = validateReferenceSelection([gif, oversized, a, a], options)
  assert.deepEqual(preflight.accepted, [a])
  assert.match(preflight.errors[0], /格式不支持/)
  assert.match(preflight.errors[1], /超过单张/)
  assert.match(preflight.errors[2], /最多支持添加 2/)
  assert.match(validateReferenceSelection([a], { ...options, maxInputs: 0 }).errors[0], /不支持/)
  assert.deepEqual(validateReferenceSelection([a], { ...options, totalBytes: UPLOAD_LIMITS.maxTotalBytes - a.size }), { accepted: [a], errors: [] })
  assert.match(validateReferenceSelection([a], { ...options, totalBytes: UPLOAD_LIMITS.maxTotalBytes }).errors[0], /总大小/)
})

test('dimension readers revoke temporary resources whether decode passes or fails', async (t) => {
  const originalImage = Object.getOwnPropertyDescriptor(globalThis, 'Image')
  t.after(() => originalImage ? Object.defineProperty(globalThis, 'Image', originalImage) : delete globalThis.Image)
  let width = 256, height = 128, fails = false
  class TestImage {
    naturalWidth = width
    naturalHeight = height
    set src(url) {
      assert.equal(url, 'blob:temporary')
      queueMicrotask(() => fails ? this.onerror() : this.onload())
    }
  }
  Object.defineProperty(globalThis, 'Image', { value: TestImage, configurable: true })
  const file = new File(['demo'], 'reference.png', { type: 'image/png' })
  const open = t.mock.method(URL, 'createObjectURL', () => 'blob:temporary')
  const revoke = t.mock.method(URL, 'revokeObjectURL', () => undefined)
  assert.deepEqual(await readImageDimensions(file), { width, height })
  width = 16
  assert.match((await readImageDimensions(file)).error, /分辨率/)
  fails = true
  assert.match((await readImageDimensions(file)).error, /无法解析/)
  assert.deepEqual(open.mock.calls.map((call) => call.arguments), [[file], [file], [file]])
  assert.deepEqual(revoke.mock.calls.map((call) => call.arguments), Array.from({ length: 3 }, () => ['blob:temporary']))
  assert.match(validateImageDimensions(Infinity, 128), /无法解析/)
  assert.match(validateImageDimensions(4000, 200), /宽高比不能超过/)
  assert.equal(validateImageDimensions(512, 32), null)
})

test('reference upload reserves and completes only after upload, with cancellation fencing', async (t) => {
  const file = new File(['demo'], 'reference.png', { type: 'image/png' })
  const reserved = { id: 'upload-id' }
  const completed = { ...reserved, status: 'uploaded' }
  const events = []
  t.mock.method(clientApi.generationUploads, 'create', async (request) => {
    events.push(['reserve', request]); return reserved
  })
  t.mock.method(clientApi.media, 'upload', async (presign, blob) => {
    events.push(['upload', presign, blob])
  })
  t.mock.method(clientApi.generationUploads, 'complete', async (id) => {
    events.push(['complete', id]); return completed
  })
  t.mock.method(clientApi.generationUploads, 'remove', async (id) => events.push(['remove', id]))
  assert.deepEqual(await uploadReferenceFile(file, { onProgress: (percent) => events.push(['progress', percent]) }), completed)
  await deleteReferenceUpload(reserved.id)
  assert.deepEqual(events, [
    ['reserve', { mimeType: file.type, sizeBytes: file.size }], ['upload', reserved, file],
    ['progress', 100], ['complete', reserved.id], ['remove', reserved.id],
  ])
  events.length = 0
  await assert.rejects(uploadReferenceFile(file, { signal: AbortSignal.abort() }), { name: 'AbortError' })
  assert.deepEqual(events, [['reserve', { mimeType: file.type, sizeBytes: file.size }]])
})

test('refreshing signed asset links tolerates older DTOs and unavailable media', async (t) => {
  const outcomes = [{ url: '/fresh', downloadUrl: '/secondary' }, { downloadUrl: '/legacy' }, {}, Error('expired')]
  const download = t.mock.method(clientApi.library, 'download', async () => {
    const outcome = outcomes.shift()
    if (outcome instanceof Error) throw outcome
    return outcome
  })
  for (const expected of ['/fresh', '/legacy', null, null]) assert.equal(await refreshGalleryAssetUrl('asset'), expected)
  assert.deepEqual(download.mock.calls.map((call) => call.arguments), Array.from({ length: 4 }, () => ['asset']))
  assert.deepEqual(jobInputsToGenerationInputs([{ uploadId: 'old-upload', position: 5 }, {}, { assetId: 'existing-asset', role: 'reference_image', position: 7 }]), [
    { uploadId: 'old-upload', position: 0, role: 'reference_image' },
    { assetId: 'existing-asset', position: 1, role: 'reference_image' },
  ])
})
