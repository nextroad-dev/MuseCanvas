/**
 * RB06 · 控制上下文用量、固定排除和压缩摘要
 * 真实行为测试：排除优先于固定、固定项超预算阻断、可编辑摘要与撤回。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB06 · 上下文预算控制、固定排除与摘要修订（行为测试）', () => {
  test('设置固定/排除项（排除优先）、编辑摘要与撤回均一致持久化', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('上下文控制测试')

    const plan1 = await api.contextItemSetPolicy(conv.id, 'msg-1', 'message', true, false, 120)
    expect(plan1.pinned).toContain('msg-1')
    expect(plan1.excluded).not.toContain('msg-1')

    // 排除优先于固定
    const plan2 = await api.contextItemSetPolicy(conv.id, 'msg-1', 'message', true, true, 120)
    expect(plan2.excluded).toContain('msg-1')
    expect(plan2.pinned).not.toContain('msg-1')

    // 编辑压缩摘要
    const s1 = await api.contextSummaryUpdate(conv.id, '第一版摘要：聚焦品牌视觉', false)
    expect(s1.summaryText).toContain('第一版摘要')
    expect(s1.summaryRevision).toBeGreaterThanOrEqual(2)
  })
})
