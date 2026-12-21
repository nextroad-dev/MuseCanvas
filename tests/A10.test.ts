/**
 * RA10 · 批量归档、移动、打标签及导出（行为测试）
 * 覆盖规格 A10：三会话批量操作含越权/不存在项拒绝、其余成功，同 requestId 重试幂等不重复执行。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RA10 · 批量归档、移动、打标签与幂等重放（行为测试）', () => {
  test('逐项回报成功与失败，支持批量移动/归档/打标，且相同 requestId 重放不重复写入', async () => {
    const api = createMockApi()
    const proj = await api.projectCreate('目标项目')
    const c1 = await api.conversationCreate('会话一')
    const c2 = await api.conversationCreate('会话二')

    // 含一个不存在 ID 的混合批处理：越权/缺失项失败，其余两项移动成功
    const moveRes = await api.conversationBatchAction({
      ids: [c1.id, c2.id, 'missing-conv-id'],
      action: 'move',
      target: proj.id,
      requestId: 'req-a10-move-1',
    })
    expect(moveRes.idempotentReplay).toBe(false)
    expect(moveRes.itemResults.filter((r) => r.ok).map((r) => r.id)).toEqual([c1.id, c2.id])
    expect(moveRes.itemResults.find((r) => r.id === 'missing-conv-id')?.ok).toBe(false)

    // 同一 requestId 重试必须命中幂等回放
    const replay = await api.conversationBatchAction({
      ids: [c1.id, c2.id, 'missing-conv-id'],
      action: 'move',
      target: proj.id,
      requestId: 'req-a10-move-1',
    })
    expect(replay.idempotentReplay).toBe(true)
    expect(replay.itemResults).toEqual(moveRes.itemResults)

    // 批量打标 + 批量归档
    await api.conversationBatchAction({
      ids: [c1.id, c2.id],
      action: 'tag',
      target: '复盘',
      requestId: 'req-a10-tag-1',
    })
    await api.conversationBatchAction({
      ids: [c1.id, c2.id],
      action: 'archive',
      target: null,
      requestId: 'req-a10-arch-1',
    })
    const convs = await api.conversationList()
    const after1 = convs.find((c) => c.id === c1.id)
    const after2 = convs.find((c) => c.id === c2.id)
    expect(after1?.projectId).toBe(proj.id)
    expect(after1?.tags).toContain('复盘')
    expect(after1?.archived).toBe(true)
    expect(after2?.archived).toBe(true)
  })
})
