import test from 'node:test'
import assert from 'node:assert/strict'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createRequire } from 'node:module'
import {
  ADMIN_DASHBOARD_REFRESH_MS, ADMIN_DASHBOARD_STALE_MS, buildChartDays, buildChartLabel,
  formatUpdatedTime, jobMediaKindLabel, normalizeDashboardDays, summarizeDashboard,
  summarizeDefaultModels, truncateJobId, useAdminDashboard, useAdminMediaModelDefaults,
  useAdminRecentJobs,
} from './admin-query.ts'
import { queryKeys } from '../../../shared/hooks/query-keys.ts'
import { clientApi } from '../../../shared/services/client-api.ts'

// Match the CommonJS export condition used by tsx for the production TS module.
const { QueryClient, QueryClientProvider } = createRequire(import.meta.url)('@tanstack/react-query')

test('admin chart prefers server buckets, keeps legacy compatibility and rejects undated entries', () => {
  const source = { days: [
    null, false, { date: false }, { date: '2026-11-01', succeeded: '71', failed: 1, total: 80 },
    { date: '2026-11-02', succeeded: 0, failed: NaN, total: 1 },
    { date: 'unknown', succeeded: 2, failed: 6 },
  ], daily: [{ date: 'legacy' }] }
  const days = normalizeDashboardDays(source)
  assert.deepEqual(days, [
    { date: '2026-11-01', succeeded: 71, failed: 1, total: 80 },
    { date: '2026-11-02', succeeded: 0, failed: 0, total: 1 },
    { date: 'unknown', succeeded: 2, failed: 6, total: 8 },
  ])
  assert.deepEqual(normalizeDashboardDays({ daily: [{ date: 'legacy', succeeded: '1' }] }), [
    { date: 'legacy', succeeded: 1, failed: 0, total: 1 },
  ])
  assert.deepEqual(normalizeDashboardDays(undefined), [])
  assert.deepEqual(normalizeDashboardDays({ noStats: true }), [])
  assert.deepEqual(buildChartDays(days, 50).map((day) => [day.label, day.shortLabel, day.successHeight, day.failHeight]), [
    ['11-01', '01', 49, 3], ['11-02', '02', 1, 0], ['unknown', 'unknown', 1, 4],
  ])
})

test('admin summary distinguishes absent data from zero, and preserves backend success-rate definition', () => {
  const days = [{ date: '2026-11-01', total: 5, succeeded: 2, failed: 1 }]
  const summary = summarizeDashboard(undefined, days)
  assert.deepEqual(summary, { total: 5, succeeded: 2, failed: 1, successRate: 2 / 3 * 100, successRateLabel: '66.7%' })
  assert.equal(buildChartLabel(days, summary), '近 7 天每日生成任务数，共 5 个，其中失败 1 个')
  assert.match(buildChartLabel([], summary), /暂无/)
  assert.equal(summarizeDashboard({ successRate7d: 92.12 }, days).successRateLabel, '92.1%')
  assert.deepEqual(summarizeDashboard({ failedJobs7d: '9', successRate7d: NaN }, []), { total: 0, succeeded: 0, failed: 9, successRate: null, successRateLabel: '—' })
  assert.equal(formatUpdatedTime(new Date(2026, 11, 8, 7, 5).getTime()), '07:05')
  for (const timestamp of [null, NaN, -1]) assert.equal(formatUpdatedTime(timestamp), '—')
})

test('admin defaults and job rows distinguish missing records without inventing model labels', () => {
  const data = [{ id: 'img', displayName: 'Image Model' }, { id: 'vid', displayName: 'Video Model' }]
  assert.deepEqual(summarizeDefaultModels({ imageModelId: 'img', videoModelId: 'gone' }, data), {
    image: { id: 'img', name: 'Image Model', state: 'ready' },
    video: { id: 'gone', name: null, state: 'unresolved' },
    complete: false,
  })
  assert.equal(summarizeDefaultModels(undefined, data).image.state, 'unset')
  assert.equal(summarizeDefaultModels({ imageModelId: 'img', videoModelId: 'vid' }, data).complete, true)
  assert.deepEqual(['image', 'video', 'other'].map(jobMediaKindLabel), ['图像', '视频', 'other'])
  assert.equal(truncateJobId('123456789xyz'), '12345678…')
  assert.equal(truncateJobId('1234'), '1234')
})

test('admin hooks register distinct query scopes, polling policy, and API parameters', async (t) => {
  const calls = []
  t.mock.method(clientApi.admin, 'getDashboard', async () => { calls.push('dashboard'); return { days: [] } })
  t.mock.method(clientApi.admin, 'getMediaModelDefaults', async () => { calls.push('defaults'); return { imageModelId: null } })
  t.mock.method(clientApi.admin, 'listJobs', async (params) => { calls.push(params); return { items: [] } })
  const client = new QueryClient()
  t.after(() => client.clear())
  function Dashboard() {
    const dashboard = useAdminDashboard()
    const defaults = useAdminMediaModelDefaults()
    const jobs = useAdminRecentJobs(4)
    return createElement('span', null, [dashboard.status, defaults.status, jobs.status].join(','))
  }
  assert.match(renderToStaticMarkup(createElement(QueryClientProvider, { client }, createElement(Dashboard))), /pending,pending,pending/)
  const expected = [
    [queryKeys.admin.dashboard, ADMIN_DASHBOARD_STALE_MS, ADMIN_DASHBOARD_REFRESH_MS, { days: [] }],
    [queryKeys.admin.mediaModelDefaults, 60_000, undefined, { imageModelId: null }],
    [queryKeys.admin.jobs({ limit: 4, scope: 'recent' }), 15_000, 30_000, { items: [] }],
  ]
  for (const [key, staleTime, refetchInterval, data] of expected) {
    const query = client.getQueryCache().find({ queryKey: key })
    assert.equal(query.options.staleTime, staleTime)
    assert.equal(query.options.refetchInterval, refetchInterval)
    assert.deepEqual(await query.fetch(), data)
  }
  assert.deepEqual(calls, ['dashboard', 'defaults', { limit: 4 }])
})
