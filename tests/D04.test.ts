/**
 * RD04 · 定位原文并核查矛盾与时效（行为测试）
 * 覆盖规格 D04：缺依据标未核实、两份冲突来源标冲突并可定位原文片段、单份依据核实。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD04 · 证据原文定位、矛盾与时效核查（行为测试）', () => {
  test('按证据数量准确区分 unverified / conflicting / verified 核查结论', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('证据核查测试')

    const checks = await api.evidenceVerifyClaims(conv.id, [
      { claimId: 'c1', claimText: '无依据声明', snapshotIds: [] },
      { claimId: 'c2', claimText: '营收 50 亿元', snapshotIds: ['snap-a', 'snap-b'] },
      { claimId: 'c3', claimText: '发布于春季', snapshotIds: ['snap-a'] },
    ])
    expect(checks[0].verdict).toBe('unverified')
    expect(checks[1].verdict).toBe('conflicting')
    expect(checks[2].verdict).toBe('verified')
  })

  test('evidenceLocateQuote 返回准确的起止字符区间以便高亮定位原文引文', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('证据定位测试')
    await expect(api.evidenceLocateQuote('snap-a', '营收 50 亿元')).rejects.toThrow(/作用域/)
    const located = await api.evidenceLocateQuote('snap-a', '营收 50 亿元', {
      conversationId: conv.id,
    })
    expect(located.quote).toBe('营收 50 亿元')
    expect(located.start).toBeGreaterThanOrEqual(0)
    expect(located.end).toBeGreaterThan(located.start)
  })
})
