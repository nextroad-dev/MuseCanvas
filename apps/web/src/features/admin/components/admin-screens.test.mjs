import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { after, before, test } from 'node:test'
import * as React from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { queryKeys } from '../../../shared/hooks/query-keys.ts'
import { mockApiFetch } from '../../../shared/services/mock-admin-api.ts'

const require = createRequire(import.meta.url)
// Next's production loader and tsx make different ESM/CJS choices. Use the same
// Context instance as the component tree rather than mixing both builds.
const { QueryClient, QueryClientProvider } = require('@tanstack/react-query')
const { ToastProvider } = require('../../../shared/components/ui/toast.tsx')
const originalReact = Object.getOwnPropertyDescriptor(globalThis, 'React')
before(() => Object.defineProperty(globalThis, 'React', { configurable: true, value: React }))
after(() => {
  if (originalReact) Object.defineProperty(globalThis, 'React', originalReact)
  else delete globalThis.React
})

const admin = queryKeys.admin
const settings = queryKeys.setup
const limits = { limit: 20 }
const modelQueries = [
  [admin.models, '/api/admin/models'],
  [admin.modelPresets, '/api/admin/model-presets'],
  [admin.providerCredentials, '/api/admin/provider-credentials'],
  [admin.plugins, '/api/admin/plugins'],
  [admin.mediaModelDefaults, '/api/admin/media-model-defaults'],
  [queryKeys.models, '/api/models'],
]

async function screen(file, exported, fixtureQueries = []) {
  const client = new QueryClient()
  for (const [key, path, pick] of fixtureQueries) {
    let fixture = typeof path === 'string' ? await mockApiFetch(path) : path
    if (pick) fixture = pick(fixture)
    client.setQueryData(key, fixture)
  }
  try {
    const View = require(`./admin-${file}-view.tsx`)[exported]
    return renderToStaticMarkup(React.createElement(
      QueryClientProvider, { client },
      React.createElement(ToastProvider, null, React.createElement(View)),
    ))
  } finally {
    client.clear()
  }
}

test('dashboard uses actual fixture aggregates and links to the audit when failures are present', async () => {
  const content = await screen('dashboard', 'AdminDashboardView', [
    ...modelQueries,
    [admin.dashboard, '/api/admin/dashboard'],
    [admin.jobs({ limit: 6 }), '/api/admin/jobs'],
  ])
  assert.match(content, /累计任务数.*1,284/s)
  assert.match(content, /近 7 天成功率.*96\.8%/s)
  assert.match(content, /href="\/admin\/jobs"[^>]*>排查失败/)
  assert.match(content, /<caption[^>]*>最近 6 条生成任务<\/caption>/)
  assert.match(content, /Seedream 4\.5/)
  assert.match(content, /Veo 3\.1/)
})

test('user administration prevents self-disable and self-delete while enabling dormant accounts', async () => {
  const content = await screen('users', 'AdminUsersView', [
    [queryKeys.session, '/api/session'],
    [admin.users(limits), '/api/admin/users'],
  ])
  assert.match(content, /自我保护已启用/)
  assert.match(content, /<button(?=[^>]*disabled="")(?=[^>]*title="不能停用当前登录的管理员账号")[^>]*>/)
  assert.match(content, /<button(?=[^>]*disabled="")(?=[^>]*title="不能删除当前登录的管理员账号")[^>]*>/)
  assert.match(content, /mira@example\.invalid.*已停用.*title="启用 mira@example\.invalid"/s)
})

test('job audit renders failed and in-progress work and an explicit empty state', async () => {
  const content = await screen('jobs', 'AdminJobsView', [
    [admin.models, '/api/admin/models'],
    [admin.jobs(limits), '/api/admin/jobs'],
  ])
  assert.match(content, /任务审计日志/)
  assert.match(content, /Seedance 2\.0 Fast/)
  assert.match(content, /生成中/)
  assert.match(content, /PROVIDER_TIMEOUT/)
  const empty = await screen('jobs', 'AdminJobsView', [[admin.jobs(limits), { items: [], total: 0, hasMore: false }]])
  assert.match(empty, /暂无任务记录/)
  assert.doesNotMatch(empty, /PROVIDER_TIMEOUT/)
})

test('invitation administration distinguishes used from available codes under both registration modes', async () => {
  const invitations = [admin.invitations, '/api/admin/invitations']
  const open = await screen('invitations', 'AdminInvitationsView', [invitations, [admin.registration, { requiresInvitation: false }]])
  assert.match(open, /开放注册/)
  assert.match(open, /MUSE-DEMO-2026.*可用/s)
  assert.match(open, /MUSE-USED-0001.*已使用/s)
  const closed = await screen('invitations', 'AdminInvitationsView', [invitations, [admin.registration, { requiresInvitation: true }]])
  assert.match(closed, /邀请制注册（需要有效邀请码）/)
})

test('OAuth providers expose distinct callback URLs and keep stored secrets write-only', async () => {
  const content = await screen('oauth', 'AdminOAuthView', [[admin.oauthProviders, '/api/admin/oauth-providers']])
  assert.match(content, /已启用 1\/2/)
  assert.match(content, /\/api\/auth\/oauth\/github\/callback/)
  assert.match(content, /\/api\/auth\/oauth\/google\/callback/)
  const secrets = [...content.matchAll(/<input(?=[^>]*type="password")[^>]*>/g)].map(([tag]) => tag)
  assert.equal(secrets.length, 2)
  for (const tag of secrets) assert.match(tag, /value=""/)
  const empty = await screen('oauth', 'AdminOAuthView', [[admin.oauthProviders, []]])
  assert.match(empty, /没有可配置的 OAuth 提供商/)
})

test('model inventory and provider credentials display meaningful configuration and survey failures', async () => {
  const models = await screen('models', 'AdminModelsView', modelQueries)
  assert.match(models, /模型配置/)
  assert.match(models, /Seedream 4\.5/)
  assert.match(models, /GPT-5\.5/)
  assert.match(models, /2 并发/)
  const credentials = await screen('providers', 'AdminProvidersView', [
    [admin.providerCredentials, '/api/admin/provider-credentials'],
    [admin.providerTemplates, '/api/admin/provider-templates', data => data.templates],
  ])
  assert.match(credentials, /Google Vertex · 演示/)
  assert.match(credentials, /CREDENTIAL_INVALID/)
  assert.match(credentials, /demo…0001/)
  assert.doesNotMatch(credentials, /type="password"[^>]*value="[^"]+"/)
})

test('plugin inventory and template history render built-in and uploaded entries by their displayed names', async () => {
  const plugins = await screen('plugins', 'AdminPluginsView', [[admin.plugins, '/api/admin/plugins']])
  assert.match(plugins, /Seedream 图像/)
  assert.match(plugins, /Veo 视频/)
  assert.match(plugins, /ark\.cn-beijing\.volces\.com/)
  const templates = await screen('prompt-templates', 'AdminPromptTemplatesView', [
    ...modelQueries,
    [admin.promptTemplates, '/api/admin/prompt-templates'],
    [admin.promptTemplateSets, '/api/admin/prompt-templates/sets'],
    [admin.promptOptimizationSettings, '/api/admin/prompt-optimization-settings'],
  ])
  assert.match(templates, /演示提示词集/)
  assert.match(templates, /经典 V2/)
  assert.match(templates, /语言模型相关设置/)
})

test('system configuration exposes completion, revision and all four labelled settings tabs', async () => {
  const content = await screen('settings', 'AdminSettingsView', [
    [settings.status, '/api/setup/status'],
    [settings.config, '/api/setup/config'],
    [settings.database, '/api/setup/database'],
    [admin.registration, '/api/admin/registration'],
  ])
  assert.match(content, /初始化已完成.*配置修订 #4/s)
  assert.match(content, /连接正常/)
  assert.match(content, /role="tablist"[^>]*aria-label="系统配置分区"/)
  for (const tab of ['站点与注册', 'SMTP 邮件', '对象存储', '运行时限制']) assert.ok(content.includes(tab), tab)
  assert.match(content, /value="MuseCanvas 演示站"/)
})

test('template entry controls protect historical versions and cannot reorder beyond the list', async () => {
  const { AdminPromptEntriesCard } = require('./admin-prompt-entries-card.tsx')
  const set = await mockApiFetch('/api/admin/prompt-templates')
  const noOp = () => {}
  const card = (editable, input = set) => renderToStaticMarkup(React.createElement(AdminPromptEntriesCard, {
    set: input, editable, busyEntryId: null, onAdd: noOp, onEdit: noOp, onDelete: noOp,
    onPreview: noOp, onMove: noOp, onExport: noOp,
  }))
  const readonly = card(false)
  assert.match(readonly, /该版本不是启用中的模板集/)
  assert.match(readonly, /写实摄影/)
  assert.match(readonly, /<button(?=[^>]*aria-label="上移 电影感画面")(?=[^>]*disabled="")[^>]*>/)
  const editable = card(true)
  assert.match(editable, /<button(?=[^>]*aria-label="上移 写实摄影")(?=[^>]*disabled="")[^>]*>/)
  assert.match(editable, /<button(?=[^>]*aria-label="下移 国风插画")(?=[^>]*disabled="")[^>]*>/)
  assert.match(editable, /<button(?=[^>]*aria-label="上移 电影感画面")(?![^>]*disabled="")[^>]*>/)
  assert.match(card(true, { ...set, entries: [] }), /该模板集还没有条目.*新增条目/s)
})
