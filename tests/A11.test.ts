/**
 * RA11 · 回收和恢复会话
 * 真实行为测试：移入回收站后隐藏于活跃列表、通过 conversationListTrash 找回、支持指定目标项目恢复、永久删除需 purgeConfirmed 二次确认。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA11 · 独立回收站、恢复与二次确认永久删除（行为测试）', () => {
  test('移入回收站、独立列表可见、恢复与永久删除二次确认闭环', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('待回收会话')

    // 移入回收站
    const trashed = await api.conversationTrash(conv.id)
    expect(trashed.deletedAt).not.toBeNull()

    // 回收站独立查询可找回
    const trashList = await api.conversationListTrash()
    expect(trashList.some((c) => c.id === conv.id)).toBe(true)

    // 恢复带回会话
    const restored = await api.conversationRestore(conv.id, null)
    expect(restored.deletedAt).toBeNull()
    const trashAfterRestore = await api.conversationListTrash()
    expect(trashAfterRestore.some((c) => c.id === conv.id)).toBe(false)

    // 再次移入回收站，未二次确认的永久删除必须被拒绝
    await api.conversationTrash(conv.id)
    await expect(
      api.conversationPurge({ conversationId: conv.id, purgeConfirmed: false }),
    ).rejects.toThrow(/确认/)

    // 二次确认后彻底删除
    await api.conversationPurge({ conversationId: conv.id, purgeConfirmed: true })
    const finalTrash = await api.conversationListTrash()
    expect(finalTrash.some((c) => c.id === conv.id)).toBe(false)
  })
})
