import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import * as React from 'react'
import { renderToStaticMarkup } from 'react-dom/server'

const originalReact = Object.getOwnPropertyDescriptor(globalThis, 'React')
before(() => Object.defineProperty(globalThis, 'React', { configurable: true, value: React }))
after(() => {
  if (originalReact) Object.defineProperty(globalThis, 'React', originalReact)
  else delete globalThis.React
})

async function render(path) {
  const { default: module } = await import(path)
  return renderToStaticMarkup(React.createElement(module.default ?? module))
}

test('the marketing page renders the full path from examples and workflow to creation', async () => {
  const content = await render('./page.tsx')
  assert.match(content, /<h1[^>]+id="hero-title"[^>]*>让创意<br\/>快速落地<\/h1>/)
  assert.match(content, /<h2[^>]+id="works-title"[^>]*>.*?作品.*?<\/h2>/s)
  assert.match(content, /<h2[^>]+id="flow-title"[^>]*>.*?流程.*?<\/h2>/s)
  assert.match(content, /<h3[^>]*>写下画面<\/h3>/)
  assert.match(content, /<h2[^>]+id="cta-title"[^>]*>现在就画第一张<\/h2>/)
  assert.match(content, /href="\/generate"/)
  assert.match(content, /href="\/privacy"/)
  assert.match(content, /href="\/terms"/)
})

test('privacy and terms render their own document and cross-link directly', async () => {
  const privacy = await render('./privacy/page.tsx')
  assert.match(privacy, /<h1[^>]*>隐私政策<\/h1>/)
  assert.match(privacy, /<h2>六、用户权利<\/h2>/)
  assert.match(privacy, /href="\/terms"/)
  const terms = await render('./terms/page.tsx')
  assert.match(terms, /<h1[^>]*>用户协议<\/h1>/)
  assert.match(terms, /<h2>六、用户行为规范<\/h2>/)
  assert.match(terms, /href="\/privacy"/)
})

test('the not-found page offers working paths back to home and studio', async () => {
  const content = await render('./not-found.tsx')
  assert.match(content, /<h1[^>]*>没有找到这个页面<\/h1>/)
  assert.match(content, /<a[^>]+href="\/"[^>]*>(?:(?!<\/a>).)*返回首页/s)
  assert.match(content, /<a[^>]+href="\/generate"[^>]*>(?:(?!<\/a>).)*进入创作台/s)
})

for (const [route, label] of [
  ['admin', '后台概览'],
  ['admin/invitations', '邀请码管理'],
  ['admin/jobs', '任务审计日志'],
  ['admin/models', '模型配置'],
  ['admin/oauth', 'OAuth 配置'],
  ['admin/plugins', '插件管理'],
  ['admin/prompt-templates', '提示词模板'],
  ['admin/providers', '供应商凭据'],
  ['admin/settings', '系统配置'],
  ['admin/users', '用户管理'],
  ['setup', '安装向导'],
  ['(workspace)/account', '账户设置'],
  ['(auth)/login', '登录页面'],
  ['(workspace)/(studio)', '工作区'],
]) {
  test(`${route} communicates a meaningful loading state rather than an empty page`, async () => {
    const content = await render(`./${route}/loading.tsx`)
    assert.match(content, /role="status"|aria-busy="true"/)
    assert.ok(content.replace(/\s+/g, '').includes(`正在加载${label.replace(/\s+/g, '')}`))
    assert.doesNotMatch(content, /<button\b/)
  })
}
