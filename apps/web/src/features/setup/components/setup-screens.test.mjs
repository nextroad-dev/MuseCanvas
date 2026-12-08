import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import * as React from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createRequire } from 'node:module'
import { setupQueryKeys } from '../lib/setup-queries.ts'
import { AdminStep } from './steps/admin-step.tsx'
import { BootstrapStep } from './steps/bootstrap-step.tsx'
import { ClaimStep } from './steps/claim-step.tsx'
import { CompleteStep } from './steps/complete-step.tsx'
import { RuntimeStep } from './steps/runtime-step.tsx'
import { SiteStep } from './steps/site-step.tsx'
import { SmtpStep } from './steps/smtp-step.tsx'
import { StorageStep } from './steps/storage-step.tsx'
import { TemplatesStep } from './steps/templates-step.tsx'

// tsx loads these TSX sources as CommonJS in this workspace. Match its React Query context.
const { QueryClient, QueryClientProvider } = createRequire(import.meta.url)('@tanstack/react-query')

const originalReact = Object.getOwnPropertyDescriptor(globalThis, 'React')
before(() => Object.defineProperty(globalThis, 'React', { configurable: true, value: React }))
after(() => {
  if (originalReact) Object.defineProperty(globalThis, 'React', originalReact)
  else delete globalThis.React
})

function show(Component, props, data) {
  const client = new QueryClient()
  if (data) client.setQueryData(setupQueryKeys.database, data)
  const noOp = () => {}
  return renderToStaticMarkup(React.createElement(QueryClientProvider, { client },
    React.createElement(Component, { onDone: noOp, onSessionLost: noOp, onCompleted: noOp, onSelectStep: noOp, onClaimed: noOp, onRefresh: noOp, onSkip: noOp, ...props }),
  ))
}

const iso = '2026-01-03T12:00:00.000Z'
const metadata = { revision: 1, updatedAt: iso }
const config = {
  site: { ...metadata, siteName: 'Example Canvas', siteUrl: 'https://canvas.example.com' },
  smtp: { ...metadata, host: 'smtp.example.com', port: 587, tlsMode: 'starttls', username: 'robot', fromAddress: 'robot@example.com', fromName: 'Example Canvas', hasSecret: true, status: 'verified' },
  storage: { ...metadata, driver: 's3', endpoint: 'https://s3.example.com', publicEndpoint: null, region: 'local-zone', bucket: 'gallery-example', accessKeyId: 'fixture-access-id', hasSecret: true, signedUrlTtlSeconds: 900, status: 'verified' },
  runtime: { ...metadata, uploadTtlSeconds: 86400, signedUrlTtlSeconds: 900, maxImageBytes: 10_000_000, maxTotalBytes: 20_000_000, maxInputs: 4, providerTimeoutMs: 300_000, maxOutputBytes: 100_000_000, jobLeaseMs: 600_000 },
  templates: { entries: [], active: null },
}

function input(content, id) {
  const element = [...content.matchAll(/<input\b[^>]+>/g)].find(([tag]) => tag.includes(`id="${id}"`))
  assert.ok(element, `missing input ${id}`)
  return element[0]
}

test('the setup claim screen reports failed cache diagnostics without asking for a visible secret', () => {
  const failed = { ready: false, checkedAt: iso, checks: [{ key: 'redis', status: 'error', message: 'Cache is offline' }, { key: 'database', status: 'ok' }] }
  const waiting = show(ClaimStep, { bootstrap: failed, hasAccess: false })
  assert.match(waiting, /启动环境检查未全部通过.*缓存服务：Cache is offline/s)
  assert.match(input(waiting, 'setup-claim-code'), /type="password"/)
  assert.match(waiting, /href="\/setup"[^>]*>重新检测/)
  const claimed = show(ClaimStep, { bootstrap: null, hasAccess: true })
  assert.match(claimed, /已领取.*初始化会话有效/s)
  assert.doesNotMatch(claimed, /id="setup-claim-code"/)
})

test('bootstrap screen masks connection host and user while reporting schema and health', () => {
  const bootstrap = { ready: true, checkedAt: iso, checks: [{ key: 'database', status: 'ok' }, { key: 'redis', status: 'ok' }] }
  const database = { driver: 'postgres', connection: { host: 'private-db.example.com', port: 5432, database: 'sandbox', user: 'maintainer' }, reachable: true, serverVersion: '17.1', schemaVersion: '0048' }
  const known = show(BootstrapStep, { status: { bootstrap } }, database)
  for (const value of ['环境就绪', '可连接', 'PostgreSQL', '5432', 'sandbox', '17.1', '0048']) assert.ok(known.includes(value), value)
  assert.doesNotMatch(known, /private-db\.example\.com|maintainer/)
  assert.match(known, /pr[•]+om/)
  assert.match(known, /ma[•]+er/)
  const pending = show(BootstrapStep, { status: {} })
  assert.match(pending, /尚未读取到环境诊断/)
  assert.match(pending, /正在读取数据库状态/)
})

test('setup renders configured site and limits and never reflects saved SMTP or object-storage secrets', () => {
  const site = show(SiteStep, { config, complete: true })
  assert.match(input(site, 'setup-site-name'), /value="Example Canvas"/)
  assert.match(input(site, 'setup-site-url'), /value="https:\/\/canvas\.example\.com"/)
  const smtp = show(SmtpStep, { config, complete: true })
  assert.match(smtp, /SMTP 已验证/)
  assert.match(input(smtp, 'setup-smtp-host'), /value="smtp\.example\.com"/)
  assert.match(input(smtp, 'setup-smtp-password'), /type="password"[^>]*value=""/)
  assert.match(smtp, /aria-label="清除已保存的 SMTP 密码"/)
  const object = show(StorageStep, { config, complete: true })
  assert.match(object, /对象存储已验证/)
  assert.match(input(object, 'setup-storage-bucket'), /value="gallery-example"/)
  assert.match(input(object, 'setup-storage-secret'), /type="password"[^>]*value=""/)
  const disk = show(StorageStep, { config: { ...config, storage: { ...config.storage, driver: 'local', localRoot: '/data/gallery', hasSecret: false } }, complete: false })
  assert.match(input(disk, 'setup-storage-local-root'), /value="\/data\/gallery"/)
  assert.doesNotMatch(disk, /id="setup-storage-secret"/)
  const runtime = show(RuntimeStep, { config, complete: false })
  assert.match(input(runtime, 'setup-runtime-maxInputs'), /value="4"/)
  assert.match(input(runtime, 'setup-runtime-jobLeaseMs'), /value="600000"/)
})

test('administrator setup requires verified mail until an administrator already exists', () => {
  const blocked = show(AdminStep, { complete: false, smtpReady: false })
  assert.match(blocked, /请先验证 SMTP/)
  assert.match(input(blocked, 'setup-admin-email'), /type="email"[^>]*disabled=""/)
  const ready = show(AdminStep, { complete: false, smtpReady: true })
  assert.doesNotMatch(input(ready, 'setup-admin-email'), /disabled=""/)
  assert.doesNotMatch(ready, /请先验证 SMTP/)
  const completed = show(AdminStep, { complete: true, smtpReady: true })
  assert.match(completed, /管理员账号已就绪/)
  assert.doesNotMatch(completed, /id="setup-admin-email"/)
})

test('optional prompt templates do not block setup, but missing required sections do', () => {
  const emptyTemplates = show(TemplatesStep, { config, complete: false })
  assert.match(emptyTemplates, /未在服务端检测到内置模板索引/)
  assert.match(emptyTemplates, /可跳过/)
  const configuredTemplates = show(TemplatesStep, { config: { ...config, templates: {
    active: { name: 'Short prompts', version: 2, entryCount: 1, updatedAt: iso },
    entries: [{ name: 'Sample format', path: 'sample', description: 'A description' }],
  } }, complete: true })
  assert.match(configuredTemplates, /已激活模板集：Short prompts.*v2 · 1 条/s)
  assert.match(configuredTemplates, /Sample format.*A description/s)
  const required = ['bootstrap', 'site', 'smtp', 'admin', 'storage', 'runtime']
  const status = Object.fromEntries([...required, 'templates'].map(key => [key, { status: required.includes(key) ? 'complete' : 'pending', updatedAt: iso }]))
  const blocked = show(CompleteStep, { status: { sections: { ...status, smtp: { status: 'pending' } } } })
  assert.match(blocked, /还有未完成的步骤：SMTP 邮件（连接已验证）/)
  assert.match(blocked, /<button[^>]+disabled=""[^>]*>完成初始化<\/button>/)
  assert.match(blocked, /去配置/)
  const ready = show(CompleteStep, { status: { sections: status } })
  assert.match(ready, /可以完成/)
  assert.doesNotMatch(ready, /<button[^>]+disabled=""[^>]*>完成初始化<\/button>|还有未完成的步骤/)
})
