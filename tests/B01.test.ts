/**
 * RB01 · 固定、排序、恢复及并排画布标签（行为测试）
 * 覆盖规格 B01：默认标签区收起、固定与排序及并排状态持久化、按会话独立恢复、关闭标签后安全切换激活项。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB01 · 画布标签页固定、排序、恢复与并排（行为测试）', () => {
  test('默认标签区收起，保存固定/排序/并排布局后可持久化恢复', async () => {
    const api = createMockApi()
    const convA = await api.conversationCreate('画布会话甲')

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
  })

  test('不同会话的画布标签布局完全隔离，关闭标签后更新激活项不污染其他会话', async () => {
    const api = createMockApi()
    const convA = await api.conversationCreate('画布会话甲')
    const convB = await api.conversationCreate('画布会话乙')

    await api.artifactTabsSave({
      conversationId: convA.id,
      tabIds: ['art-a1', 'art-a2'],
      pinned: ['art-a1'],
      split: true,
      activeId: 'art-a2',
      expanded: true,
    })
    await api.artifactTabsSave({
      conversationId: convA.id,
      tabIds: ['art-a1'],
      pinned: ['art-a1'],
      split: false,
      activeId: 'art-a1',
      expanded: true,
    })

    const afterCloseA = await api.artifactTabsGet(convA.id)
    expect(afterCloseA.tabIds).toEqual(['art-a1'])
    expect(afterCloseA.activeId).toBe('art-a1')
    expect(afterCloseA.split).toBe(false)

    const initialB = await api.artifactTabsGet(convB.id)
    expect(initialB.tabIds).toEqual([])
    expect(initialB.split).toBe(false)
  })
})
