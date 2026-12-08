import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createTestQueryClient, registeredQuery, renderQueryHooks } from '../../../test-support/react-query-harness.mjs'
import { ApiError } from '../services/api.ts'
import { clientApi } from '../services/client-api.ts'
import { JOB_POLL_MS, useCancelJob, useDeleteJob, useJob, useJobs, useRetryJob, useSeedCreatedJob } from './useJobs.ts'
import { queryKeys } from './query-keys.ts'

const { jobs, library } = queryKeys
const running = { id: 'running', status: 'running' }
const queued = { id: 'queued', status: 'queued' }
const finished = { id: 'done', status: 'succeeded' }
const page = { items: [running, queued, finished], total: 10, hasMore: true }

test('jobs list keeps pagination metadata and only polls active filtered jobs', async (t) => {
  const client = createTestQueryClient(t)
  const list = t.mock.method(clientApi.jobs, 'list', async () => page)
  for (const [filters, items, interval] of [
    [undefined, page.items, JOB_POLL_MS], [{ status: 'active', limit: 1 }, [running], JOB_POLL_MS],
    [{ status: 'succeeded' }, [finished], false], [{ status: 'failed' }, [], false],
  ]) {
    renderQueryHooks(client, () => useJobs(filters))
    const query = registeredQuery(client, jobs.list(filters))
    assert.equal(query.options.refetchInterval(query), false)
    assert.deepEqual(await query.fetch(), { ...page, items })
    assert.equal(query.options.refetchInterval(query), interval)
    query.setState({ error: new ApiError(401, 'UNAUTHORIZED', 'expired') })
    assert.equal(query.options.refetchInterval(query), false)
  }
  assert.deepEqual(list.mock.calls.map((call) => call.arguments), [[], [], [], []])
})

test('job detail only runs with a selection and no longer polls on terminal status or logout', async (t) => {
  const client = createTestQueryClient(t)
  const detail = t.mock.method(clientApi.jobs, 'detail', async (id) => id === running.id ? running : finished)
  renderQueryHooks(client, () => [useJob(null), useJob(running.id), useJob(finished.id)])
  const empty = registeredQuery(client, jobs.detail(''))
  assert.equal(empty.options.enabled, false)
  for (const [job, interval] of [[running, JOB_POLL_MS], [finished, false]]) {
    const query = registeredQuery(client, jobs.detail(job.id))
    assert.deepEqual(await query.fetch(), job)
    assert.equal(query.options.refetchInterval(query), interval)
    query.setState({ error: new ApiError(403, 'UNAUTHORIZED', 'expired') })
    assert.equal(query.options.refetchInterval(query), false)
  }
  assert.deepEqual(detail.mock.calls.map((call) => call.arguments), [[running.id], [finished.id]])
})

test('job mutations invalidate affected caches and new jobs become immediately visible', async (t) => {
  const client = createTestQueryClient(t)
  client.setQueryData(jobs.list(), page)
  client.setQueryData(jobs.detail(running.id), running)
  client.setQueryData(library.list(), { items: [] })
  client.setQueryData(queryKeys.session, { user: { id: 'actor' } })
  const cancel = t.mock.method(clientApi.jobs, 'cancel', async (id) => ({ id, status: 'cancelled' }))
  const retry = t.mock.method(clientApi.jobs, 'retry', async (id) => ({ id, status: 'queued' }))
  const remove = t.mock.method(clientApi.jobs, 'remove', async () => ({ deleted: true }))
  const mutations = renderQueryHooks(client, () => ({
    cancel: useCancelJob(), retry: useRetryJob(), remove: useDeleteJob(), seed: useSeedCreatedJob(),
  }))
  const affected = [jobs.list(), jobs.detail(running.id), library.list()]
  for (const name of ['cancel', 'retry', 'remove']) {
    for (const key of affected) registeredQuery(client, key).setState({ isInvalidated: false })
    await mutations[name].mutateAsync(running.id)
    for (const key of affected) assert.equal(client.getQueryState(key).isInvalidated, true)
    assert.equal(client.getQueryState(queryKeys.session).isInvalidated, false)
  }
  for (const api of [cancel, retry, remove]) assert.deepEqual(api.mock.calls[0].arguments, [running.id])
  const created = { id: 'created', status: 'queued' }
  await mutations.seed(created)
  assert.deepEqual(client.getQueryData(jobs.list()).items[0], created)
  assert.equal(client.getQueryData(jobs.detail(created.id)), created)
})
