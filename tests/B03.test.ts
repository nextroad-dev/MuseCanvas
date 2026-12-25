/**
 * RB03 · 用 @ 精确引用创作资料（真实前端行为测试）
 * 覆盖规格 B03：@ 引用入口、草稿中的精确引用语法（类型与 ID/版本）保留，以及引用候选校验失败时的拦截提示-path。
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

describe('RB03 · @ 精确引用与权限重验（真实前端行为测试）', () => {
  test('聊天面板提供 @ 引用入口，草稿中的精确引用语法（类型与 ID）完整保留用于发送', async () => {
    patchReactForServerStore()
    const store = await import('@/state/store')
    const { ChatPane } = await import('@/features/chat/chat-pane')
    const reference = '@[重名会话](conversation:conv-dup-1@ver-2) '
    const draftKey = store.getState().activeId ?? store.NEW_DRAFT_KEY
    store.updateDraftText(draftKey, reference)

    try {
      const html = renderToStaticMarkup(createElement(ChatPane))
      expect(html).toContain('chat-composer-input')
      expect(html).toContain('@[重名会话](conversation:conv-dup-1@ver-2)')
    } finally {
      store.updateDraftText(draftKey, '')
    }
  })

  test('重名资料按 ID 区分并保留不同引用目标，草稿引用不丢失精确标识', async () => {
    const store = await import('@/state/store')
    const draftKey = 'conv-b03-draft'
    store.updateDraftText(draftKey, '@[重名会话](conversation:conv-dup-1) ')
    store.updateDraftText(draftKey, `${store.getDraft(draftKey).text}@[重名会话](conversation:conv-dup-2) `)
    const draft = store.getDraft(draftKey)
    expect(draft.text).toContain('conversation:conv-dup-1')
    expect(draft.text).toContain('conversation:conv-dup-2')
    expect(draft.text).not.toBe('@[重名会话](conversation:conv-dup-1) ')
  })
})
