/**
 * RA11 · 回收和恢复会话（行为测试）
 * 覆盖规格 A11：移入回收站后隐藏于活跃列表、通过 conversationListTrash 找回、支持指定目标项目恢复、永久删除需 purgeConfirmed 二次确认。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA11 · 独立回收站、恢复与二次确认永久删除（行为测试）', () => {
  test('移入回收站后可在独立回收站找回，并支持恢复到指定目标项目', async () => {
    const api = createMockApi()
    const targetProject = await api.projectCreate('恢复归属项目')
    const conv = await api.conversationCreate('待回收会话')

    const trashed = await api.conversationTrash(conv.id)
    expect(trashed.deletedAt).not.toBeNull()

    const trashList = await api.conversationListTrash()
    expect(trashList.some((c) => c.id === conv.id)).toBe(true)

    const restored = await api.conversationRestore(conv.id, targetProject.id)
    expect(restored.deletedAt).toBeNull()
    expect(restored.projectId).toBe(targetProject.id)

    const trashAfterRestore = await api.conversationListTrash()
    expect(trashAfterRestore.some((c) => c.id === conv.id)).toBe(false)
  })

  test('未二次确认（purgeConfirmed: false）拒绝永久删除，二次确认后彻底清除', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('永久删除测试')
    await api.conversationTrash(conv.id)

    await expect(
      api.conversationPurge({ conversationId: conv.id, purgeConfirmed: false }),
    ).rejects.toThrow(/确认/)

    expect((await api.conversationListTrash()).some((c) => c.id === conv.id)).toBe(true)

    await api.conversationPurge({ conversationId: conv.id, purgeConfirmed: true })
    expect((await api.conversationListTrash()).some((c) => c.id === conv.id)).toBe(false)
  })
})
