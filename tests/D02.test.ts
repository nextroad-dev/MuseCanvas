/**
 * RD02 · 并行比较综合并限制预算（行为测试）
 * 覆盖规格 D02：超预算阻止发起、两路一败保留另一路并综合、取消释放预留预算。
 */
import { describe, expect, test } from 'bun:test'
import { createMockApi } from '@/lib/mock-api'

describe('RD02 · 并行模型比较、部分失败综合与原子预算（行为测试）', () => {
  test('超预算立即拒绝发起，合法预算下支持两路一败保留成功路完成综合并结算用量', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('并行比较测试')

    await expect(
      api.compareRunStart(conv.id, ['m-a', 'm-b'], 3000, 2000, 1500),
    ).rejects.toThrow(/预算/)

    const started = await api.compareRunStart(conv.id, ['m-a', 'm-b'], 10000, 2000, 1500)
    expect(started.reserved).toBe(5500)

    const synth = await api.compareRunSynthesize(
      started.id,
      [
        { runId: started.runIds[0], modelId: 'm-a', status: 'done', content: '方案甲结论', usageTokens: 800, error: null },
        { runId: started.runIds[1], modelId: 'm-b', status: 'failed', content: null, usageTokens: 0, error: '429 rate limit' },
      ],
      400,
    )
    expect(synth.status).toBe('completed')
    expect(synth.synthesisId).toBeTruthy()
    expect(synth.reserved).toBe(0)
    expect(synth.usage).toBe(1200)
  })

  test('取消进行中的并行比较运行后立即释放全部预留预算', async () => {
    const api = createMockApi()
    const conv = await api.conversationCreate('取消释放测试')
    const run2 = await api.compareRunStart(conv.id, ['m-a', 'm-b'], 10000, 2000, 1500)
    expect(run2.reserved).toBe(5500)

    const cancelled = await api.compareRunCancel(run2.id)
    expect(cancelled.status).toBe('cancelled')
    expect(cancelled.reserved).toBe(0)
  })
})
