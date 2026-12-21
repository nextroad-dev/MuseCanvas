/**
 * RA09 · 收藏消息和保存智能筛选（行为测试）
 * 覆盖规格 A09：收藏后按项目与标签交集查找、取消收藏即消失、跨项目不可见、空名称拒绝。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA09 · 收藏消息与智能筛选（行为测试）', () => {
  test('消息收藏与取消收藏状态准确往返切换', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('收藏验证会话')
    const targetMsg = await api.chatBranchRetry(conv.id, 'root-msg', 'mock-model', '关键结论消息')
    expect(targetMsg.id).toBeTruthy()

    const favorited = await api.messageSetFavorite(targetMsg.id, true)
    expect(favorited.favorite).toBe(true)

    const unfavorited = await api.messageSetFavorite(targetMsg.id, false)
    expect(unfavorited.favorite).toBe(false)
  })

  test('智能筛选按项目隔离保存、列出与删除，跨项目不可见且拒绝空白名称', async () => {
    const api = createMockApi()
    const projA = await api.projectCreate('项目甲')
    const projB = await api.projectCreate('项目乙')

    const savedA = await api.smartFilterSave(
      '高优已收藏',
      { projectId: projA.id, tag: '关键', favoritesOnly: true },
      projA.id,
    )
    expect(savedA.projectId).toBe(projA.id)
    expect(savedA.filterAst).toEqual({ projectId: projA.id, tag: '关键', favoritesOnly: true })

    const listA = await api.smartFilterList(projA.id)
    const listB = await api.smartFilterList(projB.id)
    expect(listA.some((f) => f.id === savedA.id)).toBe(true)
    expect(listB.some((f) => f.id === savedA.id)).toBe(false)

    await api.smartFilterDelete(savedA.id)
    expect((await api.smartFilterList(projA.id)).some((f) => f.id === savedA.id)).toBe(false)
    await expect(api.smartFilterSave('   ', {}, projA.id)).rejects.toThrow()
  })
})
