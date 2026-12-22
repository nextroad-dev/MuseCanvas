/**
 * RA09 · 收藏消息和保存智能筛选（行为测试）
 * 覆盖规格 A09：收藏即刷新收藏会话集合、按收藏筛选会话、快速切换仅应用最新结果与跨窗口同步。
 */
import { describe, expect, test } from 'bun:test'
import {
  collectFavoriteConversationIds,
  createFavoritesRefreshGate,
  FAVORITES_CHANGED_EVENT,
  FAVORITES_STORAGE_KEY,
  notifyFavoritesChanged,
  runFavoritesRefresh,
  subscribeFavoritesChanged,
  type FavoritesChangedDetail,
} from '@/features/sidebar/favorites-sync'
import { createMemoryStorage } from './helpers/workspace-082'

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((res) => { resolve = res })
  return { promise, resolve }
}

describe('RA09 · 收藏消息与智能筛选（行为测试）', () => {
  test('收藏后按会话去重供给仅收藏筛选，快速切换收藏时仅应用最新结果且失败不覆盖现有集合', async () => {
    const ids = collectFavoriteConversationIds([
      { conversationId: 'conv-a' },
      { conversationId: 'conv-b' },
      { conversationId: 'conv-a' },
      { conversationId: '' },
    ])
    expect([...ids]).toEqual(['conv-a', 'conv-b'])
    expect([...collectFavoriteConversationIds([])]).toEqual([])

    const gate = createFavoritesRefreshGate()
    const applied: string[][] = []
    const first = deferred<Array<{ conversationId: string }>>()
    const second = deferred<Array<{ conversationId: string }>>()
    const queue = [first, second]
    let call = 0
    const run = () =>
      runFavoritesRefresh({
        gate,
        listFavorites: () => queue[call++]!.promise,
        apply: (set) => applied.push([...set].sort()),
      })

    const p1 = run()
    const p2 = run()
    // 后发起的刷新先返回（取消收藏后旧收藏会话立即从筛选消失）
    second.resolve([{ conversationId: 'conv-latest' }, { conversationId: 'conv-latest' }])
    expect(await p2).toBe(true)
    expect(applied).toEqual([['conv-latest']])
    // 更早的过期响应晚到不得覆盖最新集合
    first.resolve([{ conversationId: 'conv-stale-a' }, { conversationId: 'conv-stale-b' }])
    expect(await p1).toBe(false)
    expect(applied).toEqual([['conv-latest']])

    const failed = await runFavoritesRefresh({
      gate,
      listFavorites: () => Promise.reject(new Error('offline')),
      apply: () => {
        throw new Error('failed lookup must not overwrite filters')
      },
    })
    expect(failed).toBe(false)
    expect(applied).toEqual([['conv-latest']])
  })

  test('收藏变更立即通知同窗订阅者并写跨窗口存储键，其他窗口 storage 事件也只触发收藏刷新且支持取消订阅', () => {
    const target = new EventTarget() as EventTarget & { localStorage?: Storage }
    target.localStorage = createMemoryStorage()
    const originalWindow = globalThis.window
    globalThis.window = target as unknown as Window & typeof globalThis
    try {
      const received: Array<FavoritesChangedDetail | undefined> = []
      const unsubscribe = subscribeFavoritesChanged((detail) => received.push(detail))

      notifyFavoritesChanged({ conversationId: 'conv-1', messageId: 'm1', favorite: true })
      expect(received).toEqual([{ conversationId: 'conv-1', messageId: 'm1', favorite: true }])
      expect(target.localStorage.getItem(FAVORITES_STORAGE_KEY)).toMatch(/^\d+$/)

      const unrelated = Object.assign(new Event('storage'), { key: 'unrelated-key' })
      target.dispatchEvent(unrelated)
      expect(received).toHaveLength(1)

      const crossWindow = Object.assign(new Event('storage'), { key: FAVORITES_STORAGE_KEY })
      target.dispatchEvent(crossWindow)
      expect(received).toHaveLength(2)
      expect(received[1]).toBeUndefined()

      const inWindow = new CustomEvent(FAVORITES_CHANGED_EVENT, {
        detail: { conversationId: 'conv-2', favorite: false },
      })
      target.dispatchEvent(inWindow)
      expect(received[2]).toEqual({ conversationId: 'conv-2', favorite: false })

      unsubscribe()
      notifyFavoritesChanged({ conversationId: 'conv-3', favorite: true })
      expect(received).toHaveLength(3)
    } finally {
      globalThis.window = originalWindow
    }
  })
})
