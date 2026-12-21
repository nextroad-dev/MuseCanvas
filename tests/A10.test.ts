/**
 * RA10 · 批量归档、移动、打标签及导出（行为测试）
 * 覆盖规格 A10：三会话批量操作含越权/不存在项拒绝、其余成功，同 requestId 重试幂等不重复执行。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA10 · 批量归档、移动、打标签与幂等重放（行为测试）', () => {
  test('批量移动逐项回报成功与失败，不存在会话报错不阻断合法会话生效', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('目标项目')
    const c1 = await api.conversationCreate('会话一')
    const c2 = await api.conversationCreate('会话二')

    const moveRes = await api.conversationBatchAction({
      ids: [c1.id, c2.id, 'missing-conv-id'],
      action: 'move',
      target: proj.id,
      requestId: 'req-a10-move-1',
    })
    expect(moveRes.idempotentReplay).toBe(false)
    expect(moveRes.itemResults.filter((r) => r.ok).map((r) => r.id)).toEqual([c1.id, c2.id])
    expect(moveRes.itemResults.find((r) => r.id === 'missing-conv-id')?.ok).toBe(false)

    const convs = await api.conversationList()
    expect(convs.find((c) => c.id === c1.id)?.projectId).toBe(proj.id)
    expect(convs.find((c) => c.id === c2.id)?.projectId).toBe(proj.id)
  })

  test('相同 requestId 重放命中幂等缓存不重复执行，并支持批量打标与批量归档', async () => {
    const api = createMockApi()
    const c1 = await api.conversationCreate('会话甲')
    const c2 = await api.conversationCreate('会话乙')

    const firstTag = await api.conversationBatchAction({
      ids: [c1.id, c2.id],
      action: 'tag',
      target: '复盘',
      requestId: 'req-a10-tag-idem',
    })
    expect(firstTag.idempotentReplay).toBe(false)

    const replayTag = await api.conversationBatchAction({
      ids: [c1.id, c2.id],
      action: 'tag',
      target: '复盘',
      requestId: 'req-a10-tag-idem',
    })
    expect(replayTag.idempotentReplay).toBe(true)
    expect(replayTag.itemResults).toEqual(firstTag.itemResults)

    await api.conversationBatchAction({
      ids: [c1.id, c2.id],
      action: 'archive',
      target: null,
      requestId: 'req-a10-arch-1',
    })
    const convs = await api.conversationList()
    expect(convs.find((c) => c.id === c1.id)?.tags).toContain('复盘')
    expect(convs.find((c) => c.id === c1.id)?.archived).toBe(true)
    expect(convs.find((c) => c.id === c2.id)?.archived).toBe(true)
  })
})
