import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createTestQueryClient, registeredQuery, renderQueryHooks } from '../../../test-support/react-query-harness.mjs'
import { ApiError } from '../services/api.ts'
import { clientApi } from '../services/client-api.ts'
import { queryKeys } from './query-keys.ts'
import { findCachedAsset, libraryItems, useAssetDetail, useAssetDownloadUrl, useBatchDeleteAssets, useDeleteAsset, useLibrary } from './useLibrary.ts'

test('asset lookup ignores detail caches and finds later pages of filtered lists', (t) => {
  const client = createTestQueryClient(t)
  const target = { id: 'target', prompt: 'from list' }
  client.setQueryData(queryKeys.library.detail('other'), { id: 'other' })
  client.setQueryData(queryKeys.library.detail('target'), { id: 'target', prompt: 'detail' })
  client.setQueryData(queryKeys.library.list({ kind: 'video' }), {
    pages: [{ items: [{ id: 'first' }] }, { items: [target] }],
    pageParams: [undefined, 'cursor'],
  })
  assert.deepEqual(findCachedAsset(client, 'target'), target)
  assert.equal(findCachedAsset(client, 'other'), null)
  assert.equal(findCachedAsset(client, 'missing'), null)
})

test('asset lookup skips absent/malformed lists and pages without throwing', (t) => {
  const client = createTestQueryClient(t)
  client.getQueryCache().build(client, { queryKey: queryKeys.library.list({ q: 'pending' }) })
  client.setQueryData(queryKeys.library.list({ q: 'wrong shape' }), { id: 'detail-like' })
  client.setQueryData(queryKeys.library.list({ q: 'wrong pages' }), { pages: {} })
  const target = { id: 'target' }
  client.setQueryData(queryKeys.library.list(), {
    pages: [null, {}, { items: null }, { items: {} }, { items: [null, target] }],
    pageParams: [],
  })
  assert.deepEqual(findCachedAsset(client, 'target'), target)
  assert.equal(findCachedAsset(client, 'missing'), null)
})

test('asset detail cache hit resolves through QueryClient without a network request', async (t) => {
  const client = createTestQueryClient(t)
  const target = { id: 'target' }
  client.setQueryData(queryKeys.library.list(), { pages: [{ items: [target] }], pageParams: [] })
  t.mock.method(clientApi.library, 'detail', () => assert.fail('unexpected network request'))
  renderQueryHooks(client, () => useAssetDetail('target'))
  const query = registeredQuery(client, queryKeys.library.detail('target'))
  assert.equal(query.options.enabled, true)
  assert.deepEqual(await query.fetch(), target)
})

test('asset detail cache miss reads the owner-scoped detail endpoint', async (t) => {
  const client = createTestQueryClient(t)
  const target = { id: 'target' }
  const calls = []
  t.mock.method(clientApi.library, 'detail', async (id) => {
    calls.push(id)
    return target
  })
  renderQueryHooks(client, () => useAssetDetail('target'))
  assert.deepEqual(await registeredQuery(client, queryKeys.library.detail('target')).fetch(), target)
  assert.deepEqual(calls, ['target'])
})

test('asset detail propagates the detail endpoint not-found response unchanged', async (t) => {
  const client = createTestQueryClient(t)
  const missing = new ApiError(404, 'NOT_FOUND', 'asset not found')
  t.mock.method(clientApi.library, 'detail', async () => { throw missing })
  renderQueryHooks(client, () => useAssetDetail('missing'))
  await assert.rejects(registeredQuery(client, queryKeys.library.detail('missing')).fetch(), (error) => error === missing)
})

function seedDeleteCaches(client) {
  client.setQueryData(queryKeys.library.list(), { pages: [{ items: [] }], pageParams: [] })
  client.setQueryData(queryKeys.jobs.root, [])
}

function assertDeleteCachesInvalidated(client) {
  assert.equal(client.getQueryState(queryKeys.library.list()).isInvalidated, true)
  assert.equal(client.getQueryState(queryKeys.jobs.root).isInvalidated, true)
}

test('batch delete continues past a removed sibling output to an unrelated asset', async (t) => {
  const client = createTestQueryClient(t)
  seedDeleteCaches(client)
  const remaining = new Map([['output-1', 'job-1'], ['output-2', 'job-1'], ['output-3', 'job-2']])
  const calls = []
  t.mock.method(clientApi.library, 'remove', async (id) => {
    calls.push(id)
    const jobId = remaining.get(id)
    if (!jobId) throw new ApiError(404, 'NOT_FOUND', 'already removed')
    for (const [assetId, parentJobId] of remaining) {
      if (parentJobId === jobId) remaining.delete(assetId)
    }
  })
  const ids = ['output-1', 'output-2', 'output-3']
  assert.deepEqual(await renderQueryHooks(client, useBatchDeleteAssets).mutateAsync(ids), ids)
  assert.deepEqual(calls, ids)
  assert.equal(remaining.size, 0)
  assertDeleteCachesInvalidated(client)
})

for (const failure of [
  new ApiError(404, 'HTTP_404', 'missing'),
  new ApiError(410, 'NOT_FOUND', 'missing'),
]) {
  test(`batch delete accepts missing assets (${failure.status}/${failure.code})`, async (t) => {
    const client = createTestQueryClient(t)
    const calls = []
    t.mock.method(clientApi.library, 'remove', async (id) => {
      calls.push(id)
      if (id === 'missing') throw failure
    })
    const ids = ['missing', 'remaining']
    assert.deepEqual(await renderQueryHooks(client, useBatchDeleteAssets).mutateAsync(ids), ids)
    assert.deepEqual(calls, ids)
  })
}

for (const failure of [
  new ApiError(403, 'FORBIDDEN', 'forbidden'),
  new ApiError(500, 'INTERNAL_ERROR', 'server failure'),
  new ApiError(0, 'NETWORK_ERROR', 'network failure'),
  new Error('unexpected failure'),
]) {
  test(`batch delete propagates ${failure.message} and invalidates partial deletions`, async (t) => {
    const client = createTestQueryClient(t)
    seedDeleteCaches(client)
    const calls = []
    t.mock.method(clientApi.library, 'remove', async (id) => {
      calls.push(id)
      if (id === 'failed') throw failure
    })
    await assert.rejects(
      renderQueryHooks(client, useBatchDeleteAssets).mutateAsync(['deleted', 'failed', 'not-attempted']),
      (error) => error === failure,
    )
    assert.deepEqual(calls, ['deleted', 'failed'])
    assertDeleteCachesInvalidated(client)
  })
}

test('gallery keyset paging forwards search/filter controls and keeps page order', async (t) => {
  const client = createTestQueryClient(t)
  const result = t.mock.method(clientApi.library, 'list', async ({ cursor }) =>
    cursor ? { hasMore: false, nextCursor: null, items: [{ id: 'second' }] } : { hasMore: true, nextCursor: 'opaque', items: [{ id: 'first' }] },
  )
  const filters = { q: 'fog', kind: 'image', eligible: true }
  const key = queryKeys.library.list({ ...filters, limit: 30 })
  const render = () => renderQueryHooks(client, () => useLibrary(filters))
  assert.deepEqual(libraryItems(render().data), [])
  await registeredQuery(client, key).fetch()
  assert.equal(render().hasNextPage, true)
  await render().fetchNextPage()
  assert.equal(render().hasNextPage, false)
  assert.deepEqual(libraryItems(render().data), [{ id: 'first' }, { id: 'second' }])
  assert.deepEqual(result.mock.calls.map((call) => call.arguments[0]), [
    { ...filters, limit: 30 }, { ...filters, limit: 30, cursor: 'opaque' },
  ])
})

test('download refreshes the asset signature, and deleting a single asset invalidates jobs', async (t) => {
  const client = createTestQueryClient(t)
  seedDeleteCaches(client)
  const getDownload = t.mock.method(clientApi.library, 'download', async () => ({ url: 'https://media.example.invalid/signed-fixture' }))
  const remove = t.mock.method(clientApi.library, 'remove', async () => ({ deleted: true }))
  const { detail, download, deleteAsset } = renderQueryHooks(client, () => ({
    detail: useAssetDetail(null), download: useAssetDownloadUrl(), deleteAsset: useDeleteAsset(),
  }))
  assert.equal(detail.fetchStatus, 'idle')
  assert.equal(registeredQuery(client, queryKeys.library.detail('')).options.enabled, false)
  assert.match((await download.mutateAsync('asset')).url, /signed-fixture/)
  assert.deepEqual(getDownload.mock.calls[0].arguments, ['asset'])
  assert.equal(client.getQueryState(queryKeys.jobs.root).isInvalidated, false)
  assert.deepEqual(await deleteAsset.mutateAsync('asset'), { deleted: true })
  assert.deepEqual(remove.mock.calls[0].arguments, ['asset'])
  assertDeleteCachesInvalidated(client)
})
