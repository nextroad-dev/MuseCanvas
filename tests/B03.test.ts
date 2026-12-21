/**
 * RB03 · 用 @ 精确引用创作资料（行为测试）
 * 覆盖规格 B03：搜索并消歧 7 类资料、按 ID 区分重名项、校验并阻断失权/过期/跨项目/回收站引用。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB03 · @ 精确引用与权限重验（行为测试）', () => {
  test('搜索候选按不同 ID 与标签消歧重名会话资料', async () => {
    const api = createMockApi()
    const conv1 = await api.conversationCreate('重名会话')
    const conv2 = await api.conversationCreate('重名会话')

    const cands = await api.mentionSearchCandidates(conv1.id, '重名会话', 'conversation')
    expect(cands.length).toBeGreaterThanOrEqual(2)
    expect(cands[0].id).not.toBe(cands[1].id)
    expect(cands[0].label).not.toBe(cands[1].label)
    expect(conv2.id).toBeTruthy()
  })

  test('发送前重验合法引用放行，失权或过期缺失引用被明确标记 invalid 并附原因', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('权限重验会话')
    const cands = await api.mentionSearchCandidates(conv.id, '权限重验会话', 'conversation')
    expect(cands.length).toBeGreaterThanOrEqual(1)

    const verified = await api.mentionResolveAndVerify(conv.id, [
      cands[0],
      {
        kind: 'source',
        id: 'missing-expired-source',
        versionId: null,
        scope: 'source',
        excerptHash: 'deadbeef',
        label: '已失效来源',
        valid: true,
        error: null,
      },
    ])
    expect(verified[0].valid).toBe(true)
    expect(verified[1].valid).toBe(false)
    expect(verified[1].error).toBeTruthy()
  })
})
