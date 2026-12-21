/**
 * RB01 · 固定、排序、恢复及并排画布标签（行为测试）
 * 覆盖规格 B01：默认标签区收起、固定与排序及并排状态持久化、按会话独立恢复。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB01 · 画布标签页固定、排序、恢复与并排（行为测试）', () => {
  test('默认标签区收起，保存固定/排序/并排布局后可恢复且不同会话互不干扰', async () => {
    const api = createMockApi()
    const convA = await api.conversationCreate('画布会话甲')
    const convB = await api.conversationCreate('画布会话乙')

    const initialA = await api.artifactTabsGet(convA.id)
    expect(initialA.expanded).toBe(false)
    expect(initialA.split).toBe(false)
    expect(initialA.tabIds).toEqual([])

    const savedA = await api.artifactTabsSave({
      conversationId: convA.id,
      tabIds: ['art-2', 'art-1', 'art-3'],
      pinned: ['art-2'],
      split: true,
      activeId: 'art-1',
      expanded: true,
    })
    expect(savedA.pinned).toEqual(['art-2'])
    expect(savedA.tabIds).toEqual(['art-2', 'art-1', 'art-3'])
    expect(savedA.split).toBe(true)

    const reloadedA = await api.artifactTabsGet(convA.id)
    expect(reloadedA).toEqual(savedA)

    // 另一会话保持默认独立布局
    const initialB = await api.artifactTabsGet(convB.id)
    expect(initialB.tabIds).toEqual([])
    expect(initialB.split).toBe(false)
  })
})
