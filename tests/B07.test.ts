/**
 * RB07 · 临时会话并检查脱敏请求（真实前端行为测试）
 * 覆盖规格 B07：聊天面板提供脱敏预览入口，临时会话草稿在内存键下清理后不残留文本/来源/搜索设置。
 */
import { afterAll, describe, expect, test, mock } from 'bun:test'
import * as React from 'react'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'

const originalReact = await import('react')

afterAll(() => {
  mock.module('react', () => originalReact)
})

function patchReactForServerStore() {
  const patched = {
    ...originalReact,
    useSyncExternalStore: (_subscribe: unknown, getSnapshot: () => unknown) => getSnapshot(),
  }
  mock.module('react', () => ({ ...patched, default: patched }))
}

describe('RB07 · 临时会话（零落盘）与脱敏请求预览（真实前端行为测试）', () => {
  test('聊天面板提供脱敏预览入口，未开启临时模式时不显示临时会话横幅', async () => {
    patchReactForServerStore()
    const { ChatPane } = await import('@/features/chat/chat-pane')
    const html = renderToStaticMarkup(createElement(ChatPane))

    expect(html).toContain('脱敏预览')
    expect(html).not.toContain('临时会话进行中')
    expect(html).not.toContain('临时会话模式')
  })

  test('临时会话内存草稿的文本、来源、临时搜索与联网开关可全部清空，且不影响普通会话草稿', async () => {
    const store = await import('@/state/store')
    const ephemeralKey = '__ephemeral__:ephemeral-b07'
    const regularKey = 'conv-b07-regular'
    const source = {
      id: 'src-1',
      title: '来源',
      url: 'https://example.invalid/a',
      snippet: '摘要',
      publishedAt: null,
      retrievedAt: 1,
      providerId: 'prov-1',
      providerName: 'Provider',
      query: '关键词',
    }

    store.updateDraftText(regularKey, '普通会话草稿')
    store.updateDraftText(ephemeralKey, '临时会话敏感内容')
    store.updateDraftSources(ephemeralKey, [source])
    store.updateDraftTempSearchProvider(ephemeralKey, 'prov-temp')
    store.updateDraftWebSearchEnabled(ephemeralKey, true)

    expect(store.getDraft(ephemeralKey)).toMatchObject({
      text: '临时会话敏感内容',
      tempSearchProviderId: 'prov-temp',
      webSearchEnabled: true,
    })
    expect(store.getDraft(ephemeralKey).sources).toHaveLength(1)

    // 与 ChatPane 关闭临时会话时的清理路径一致：清空内存键下所有草稿字段。
    store.updateDraftText(ephemeralKey, '')
    store.updateDraftSources(ephemeralKey, [])
    store.updateDraftTempSearchProvider(ephemeralKey, null)
    store.updateDraftWebSearchEnabled(ephemeralKey, false)

    const cleared = store.getDraft(ephemeralKey)
    expect(cleared.text).toBe('')
    expect(cleared.sources).toEqual([])
    expect(cleared.tempSearchProviderId).toBeNull()
    expect(cleared.webSearchEnabled).toBe(false)
    expect(store.getDraft(regularKey).text).toBe('普通会话草稿')
  })
})
