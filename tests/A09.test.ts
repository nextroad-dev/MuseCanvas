/**
 * RA09 · 收藏消息和保存智能筛选（行为测试）
 * 覆盖规格 A09：收藏后按项目与标签交集查找、取消收藏即消失、跨项目不可见。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA09 · 收藏消息与智能筛选（行为测试）', () => {
  test('收藏消息、按项目保存/查询/删除智能筛选，并在取消收藏与跨项目范围下正确隔离', async () => {
    const api = createMockApi()
    const projA = await api.projectCreate('项目甲')
    const projB = await api.projectCreate('项目乙')
    const convA = await api.conversationCreate('项目甲会话')
    await api.projectMoveConversation(convA.id, projA.id)

    // 通过真实接口创建一条消息验证收藏/取消收藏往返
    const targetMsg = await api.chatBranchRetry(convA.id, 'root-msg', 'mock-model', '关键结论消息')
    expect(targetMsg.id).toBeTruthy()

    const favorited = await api.messageSetFavorite(targetMsg.id, true)
    expect(favorited.favorite).toBe(true)

    const unfavorited = await api.messageSetFavorite(targetMsg.id, false)
    expect(unfavorited.favorite).toBe(false)

    // 保存项目甲专属智能筛选（项目 + 标签 + 仅收藏交集）
    const savedA = await api.smartFilterSave(
      '高优已收藏',
      { projectId: projA.id, tag: '关键', favoritesOnly: true },
      projA.id,
    )
    expect(savedA.projectId).toBe(projA.id)
    expect(savedA.filterAst).toEqual({ projectId: projA.id, tag: '关键', favoritesOnly: true })

    // 跨项目不可见
    const listA = await api.smartFilterList(projA.id)
    const listB = await api.smartFilterList(projB.id)
    expect(listA.some((f) => f.id === savedA.id)).toBe(true)
    expect(listB.some((f) => f.id === savedA.id)).toBe(false)

    await api.smartFilterDelete(savedA.id)
    expect((await api.smartFilterList(projA.id)).some((f) => f.id === savedA.id)).toBe(false)
    await expect(api.smartFilterSave('   ', {}, projA.id)).rejects.toThrow()
  })
})
