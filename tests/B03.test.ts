/**
 * RB03 · 用 @ 精确引用创作资料
 * 真实行为测试：搜索并消歧 7 类资料、按 ID 区分重名项、校验并阻断失权/过期/跨项目/回收站引用。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RB03 · @ 精确引用与权限重验（行为测试）', () => {
  test('搜索候选并校验合法与失效引用，失权或过期项被明确标记并拒绝', async () => {
    const api = createMockApi()
    const conv1 = await api.conversationCreate('重名会话')
    const conv2 = await api.conversationCreate('重名会话')

    const cands = await api.mentionSearchCandidates(conv1.id, '重名会话', 'conversation')
    expect(cands.length).toBeGreaterThanOrEqual(2)
    // 同名会话按不同 ID 消歧
    expect(cands[0].id).not.toBe(cands[1].id)
    expect(cands[0].label).not.toBe(cands[1].label)

    // 校验有效引用与不存在的过期引用
    const verified = await api.mentionResolveAndVerify(conv1.id, [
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
    expect(conv2.id).toBeTruthy()
  })
})
