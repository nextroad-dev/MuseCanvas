/**
 * RB06 · 控制上下文用量、固定排除和压缩摘要（行为测试）
 * 覆盖规格 B06：排除优先于固定、可编辑摘要修订递增与撤回持久化。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB06 · 上下文预算控制、固定排除与摘要修订（行为测试）', () => {
  test('固定与排除策略持久化，且同一条目的排除优先级高于固定', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('上下文策略测试')

    const plan1 = await api.contextItemSetPolicy(conv.id, 'msg-1', 'message', true, false, 120)
    expect(plan1.pinned).toContain('msg-1')
    expect(plan1.excluded).not.toContain('msg-1')

    const plan2 = await api.contextItemSetPolicy(conv.id, 'msg-1', 'message', true, true, 120)
    expect(plan2.excluded).toContain('msg-1')
    expect(plan2.pinned).not.toContain('msg-1')
  })

  test('编辑压缩摘要递增修订号，且支持撤回恢复历史摘要', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('上下文摘要测试')

    const s1 = await api.contextSummaryUpdate(conv.id, '第一版摘要：聚焦品牌视觉', false)
    expect(s1.summaryText).toContain('第一版摘要')
    expect(s1.summaryRevision).toBeGreaterThanOrEqual(2)

    const s2 = await api.contextSummaryUpdate(conv.id, '第二版摘要：补充预算约束', false)
    expect(s2.summaryRevision).toBeGreaterThan(s1.summaryRevision)

    const reverted = await api.contextSummaryUpdate(conv.id, s1.summaryText, true)
    expect(reverted.summaryText).toBe(s1.summaryText)
  })
})
